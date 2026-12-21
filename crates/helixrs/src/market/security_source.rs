//! The security port: a source answers a list of identifiers with bond
//! statics, and a market fills its security master from one.
//!
//! A sibling of the recipe port in [`source`](super::source), in the same
//! style: absence is a gap, a failure is not a gap, and the market asks only
//! for what it lacks. Two things differ. The ask carries **no date for the
//! static** — a security's static is always the latest the source holds, so
//! a date every source would have to ignore is not stated. And each answer is
//! paired with the identifier it answers **as asked**: an identifier may be a
//! ticker or a FIGI while the static it resolves to is keyed by an ISIN, and
//! only the source knows the two are one security.
//!
//! # Quotes beside statics
//!
//! A fill on a dated market also wants each bond's quote at that date, so
//! the ask says so: [`SecurityAsk::quotes_as_of`] is the market's date, and a
//! source that can serve a price with its static answers both in one
//! [`SecurityAnswer`]. That date is for the quotes alone: a dated market
//! states its date apart, as [`SecurityAsk::names_as_of`], for a source that
//! resolves a name which moves, such as a government benchmark. A source that
//! knows nothing of quotes answers statics, and the market asks its
//! market-data port once for the quotes left over — see
//! [`MarketContext::with_securities_from`].

use std::fmt;

use jiff::civil::Date;

use super::risk::CurveId;
use super::source::{BondQuoteMark, Demand, FetchReport, SourceError};
use super::store::MarketContext;
use crate::instruments::bonds::{FixedRateBond, StaticError};
use crate::statics::securities::BondStatic;
use crate::statics::security_master::SecurityConflict;

/// What a security source is asked about: identifiers, and whether their
/// quotes are wanted with them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SecurityAsk {
    /// The identifiers the market does not hold, in the order they were
    /// named, each once. Opaque strings: an ISIN, a FIGI, a ticker — the
    /// source decides what each is.
    pub ids: Vec<String>,
    /// The date quotes are wanted at — the market's own — or `None` where
    /// only statics are asked for. It dates the quotes alone: the static is
    /// the latest the source holds either way. A source may ignore it.
    pub quotes_as_of: Option<Date>,
    /// The date a name that moves is read at — the market's own, whether or
    /// not quotes are wanted — or `None` on an undated market. An identifier
    /// may name a role and not a security: a government benchmark is the
    /// bond its issuer's curve holds at a tenor on a day, and another bond a
    /// year on. This date says which day; it dates which security a name
    /// means and never the static, which is still the latest the source
    /// holds. A source whose identifiers are all securities ignores it.
    pub names_as_of: Option<Date>,
}

/// What a security source answered: statics, and the quotes it chose to
/// serve with them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SecurityAnswer {
    /// The statics held, each paired with the identifier it answers exactly
    /// as it was asked.
    pub securities: Vec<(String, BondStatic)>,
    /// The quotes held at [`SecurityAsk::quotes_as_of`], each under the
    /// identifier asked or the static's own. Empty from a source that serves
    /// statics alone.
    pub bond_quotes: Vec<BondQuoteMark>,
}

/// Statics alone are an answer: a source that knows nothing of quotes ends
/// with `.into()`.
impl From<Vec<(String, BondStatic)>> for SecurityAnswer {
    fn from(securities: Vec<(String, BondStatic)>) -> Self {
        SecurityAnswer {
            securities,
            bond_quotes: Vec::new(),
        }
    }
}

/// A source of security statics.
pub trait SecuritySource: Send + Sync {
    /// The statics the source holds for the identifiers `ask` names, each
    /// paired with the identifier it answers exactly as it was asked — and,
    /// where `ask.quotes_as_of` is set and the source serves prices, their
    /// quotes at that date. An identifier the source does not hold it leaves
    /// out. A static's own `instrument_id` is its canonical identifier — the
    /// ISIN where the security has one — and need not be the identifier
    /// asked.
    ///
    /// # Errors
    /// [`SourceError`] where the source itself failed; never for an
    /// identifier it does not hold.
    fn securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError>;

    /// [`securities`](Self::securities) for identifiers the market already
    /// holds: what the source holds for them **now**. A source that keeps
    /// its answers reads past them here; the default asks through
    /// `securities`.
    ///
    /// # Errors
    /// As [`securities`](Self::securities).
    fn refresh_securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
        self.securities(ask)
    }
}

/// Why a fill returned no market.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SecurityFillError {
    /// The identifiers the source did not answer — every one of them.
    Unanswered(Vec<String>),
    /// The source answered a static the bond builder refuses.
    Invalid(StaticError),
    /// An answered identifier already names a different security.
    Conflict(SecurityConflict),
    /// The source failed.
    Source(SourceError),
}

impl fmt::Display for SecurityFillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SecurityFillError::Unanswered(ids) => write!(
                f,
                "the source answered no security for {} identifier(s): {}",
                ids.len(),
                ids.join("; ")
            ),
            SecurityFillError::Invalid(e) => write!(f, "the source answered an invalid {e}"),
            SecurityFillError::Conflict(e) => e.fmt(f),
            SecurityFillError::Source(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for SecurityFillError {
    /// The error this one wraps, where it wraps one.
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Invalid(error) => Some(error),
            Self::Conflict(error) => Some(error),
            Self::Source(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SourceError> for SecurityFillError {
    fn from(e: SourceError) -> Self {
        SecurityFillError::Source(e)
    }
}

impl MarketContext {
    /// This market with the securities `source` holds for `ids` in its
    /// master. The source is asked only for the identifiers the master does
    /// not already resolve — by canonical identifier or by alias — and not at
    /// all where it resolves every one. Each answer is validated as the bond
    /// builder validates it, and an identifier answered by a static that does
    /// not itself list it is recorded as an alias of that static, so asking
    /// again by the same string never reaches the source.
    ///
    /// A held security is never asked again: replacing a static is an
    /// explicit [`with_securities`](Self::with_securities).
    ///
    /// # Quotes
    ///
    /// With `quotes`, on a dated market, the fill also binds a quote at the
    /// market's date — as [`with_bond_quote`](Self::with_bond_quote) binds it
    /// — for every identifier named whose security has neither a held quote
    /// nor a pinned spread. The date is the market's own and there is no
    /// other: a quote from another date would solve a spread that disagrees
    /// with the market's curves, so a past price is had by filling a market
    /// at that date. Quotes the security source answers with its statics are
    /// bound directly; the rest are asked of this market's own market-data
    /// port, in one call. An undated market has no date to hold a quote
    /// under, and fills statics only, as does `quotes = false`.
    ///
    /// A quote that cannot be bound does not lose the statics. The market
    /// comes back holding every static and every quote it could bind, and
    /// its [`last_fetch`](Self::last_fetch) has one `bond_quote` row per
    /// identifier a quote was wanted for: `answered`; `missing`, where no
    /// port answered it; or `unbound`, where one did and the reason says what
    /// stopped it — the discount curve of the bond's currency not held, a
    /// stamp after the market's date, a price no spread reprices. The fill
    /// never fetches a curve.
    ///
    /// # Errors
    /// [`SecurityFillError::Unanswered`] listing every identifier the source
    /// left out; [`SecurityFillError::Invalid`] naming a static the bond
    /// builder refuses; [`SecurityFillError::Conflict`] where an answer
    /// claims an identifier another security holds;
    /// [`SecurityFillError::Source`] where the security source or the
    /// market-data port failed. No market is returned in any of them.
    pub fn with_securities_from<I: AsRef<str>>(
        &self,
        ids: &[I],
        source: &dyn SecuritySource,
        quotes: bool,
    ) -> Result<MarketContext, SecurityFillError> {
        let quotes_as_of = if quotes { self.as_of() } else { None };
        let (market, answered) = self.with_statics_from(ids, source, quotes_as_of)?;
        match quotes_as_of {
            Some(as_of) => market.with_quotes_for(ids, as_of, answered),
            None => Ok(market),
        }
    }

    /// The static half of a fill: this market holding the securities `source`
    /// answers for those of `ids` it lacks, and whatever quotes came with
    /// them.
    fn with_statics_from<I: AsRef<str>>(
        &self,
        ids: &[I],
        source: &dyn SecuritySource,
        quotes_as_of: Option<Date>,
    ) -> Result<(MarketContext, Vec<BondQuoteMark>), SecurityFillError> {
        let mut missing: Vec<String> = Vec::new();
        for id in ids.iter().map(AsRef::as_ref) {
            if self.try_security(id).is_none() && !missing.iter().any(|m| m == id) {
                missing.push(id.to_owned());
            }
        }
        if missing.is_empty() {
            return Ok((self.clone(), Vec::new()));
        }
        let ask = SecurityAsk {
            ids: missing,
            quotes_as_of,
            names_as_of: self.as_of(),
        };
        let SecurityAnswer {
            securities: answers,
            bond_quotes,
        } = source.securities(&ask)?;

        let unanswered: Vec<String> = ask
            .ids
            .iter()
            .filter(|id| {
                !answers
                    .iter()
                    .any(|(asked, stat)| asked == *id || stat.is_known_as(id))
            })
            .cloned()
            .collect();
        if !unanswered.is_empty() {
            return Err(SecurityFillError::Unanswered(unanswered));
        }

        let mut specs = Vec::with_capacity(answers.len());
        for (asked, mut stat) in answers {
            FixedRateBond::from_security(&stat).map_err(SecurityFillError::Invalid)?;
            if !stat.is_known_as(&asked) {
                stat.aliases.push(asked);
            }
            specs.push(stat);
        }
        let market = self
            .clone()
            .with_securities(specs)
            .map_err(SecurityFillError::Conflict)?;
        Ok((market, bond_quotes))
    }

    /// This market with each of `answers` — statics a refresh was answered,
    /// each with the identifier it was asked under — in place of the security
    /// it held there, keeping the aliases the held one resolved by.
    pub(crate) fn with_statics_replaced(
        &self,
        answers: Vec<(String, BondStatic)>,
    ) -> Result<MarketContext, SecurityFillError> {
        if answers.is_empty() {
            return Ok(self.clone());
        }
        let mut specs = Vec::with_capacity(answers.len());
        for (asked, mut stat) in answers {
            FixedRateBond::from_security(&stat).map_err(SecurityFillError::Invalid)?;
            let held = self.try_security(&asked).map(|held| held.aliases.clone());
            for alias in held.into_iter().flatten().chain([asked]) {
                if !stat.is_known_as(&alias) {
                    stat.aliases.push(alias);
                }
            }
            specs.push(stat);
        }
        self.clone()
            .with_securities(specs)
            .map_err(SecurityFillError::Conflict)
    }

    /// The quote half of a fill: this market with a quote bound, as of
    /// `as_of`, for every one of `ids` whose security has neither a held
    /// quote nor a pinned spread — from `answered` first, then from one call
    /// to this market's market-data port for the rest — and a fetch report
    /// saying what became of each.
    fn with_quotes_for<I: AsRef<str>>(
        self,
        ids: &[I],
        as_of: Date,
        answered: Vec<BondQuoteMark>,
    ) -> Result<MarketContext, SecurityFillError> {
        let mut wanting: Vec<String> = Vec::new();
        for id in ids.iter().map(AsRef::as_ref) {
            let Some(canonical) = self.securities().canonical(id).map(str::to_owned) else {
                continue;
            };
            if self.try_bond_quote(&canonical).is_none()
                && self
                    .curve(&CurveId::SecuritySpread(canonical.clone()))
                    .is_none()
                && !wanting.contains(&canonical)
            {
                wanting.push(canonical);
            }
        }
        if wanting.is_empty() {
            return Ok(self);
        }

        // Every quote under its security's canonical identifier.
        let canonical = |mut quote: BondQuoteMark| {
            if let Some(id) = self.securities().canonical(&quote.id) {
                quote.id = id.to_owned();
            }
            quote
        };
        let mut held: Vec<BondQuoteMark> = answered.into_iter().map(canonical).collect();
        let rest: Vec<String> = wanting
            .iter()
            .filter(|id| !held.iter().any(|q| q.id == **id))
            .cloned()
            .collect();
        if !rest.is_empty()
            && let Some(port) = self.data_source()
        {
            let demand = Demand::of_bond_quotes(as_of, rest);
            let data = port.market_data().fetch(&demand, as_of)?;
            held.extend(data.bond_quotes.into_iter().map(canonical));
        }

        let mut market = self.clone();
        let mut rows = Vec::with_capacity(wanting.len());
        for id in wanting {
            let (status, reason) = match held.iter().find(|q| q.id == id) {
                None => ("missing", "not answered".to_owned()),
                Some(quote) if quote.observed > as_of => (
                    "unbound",
                    format!(
                        "stamped {}, after the market's as-of {as_of}",
                        quote.observed
                    ),
                ),
                Some(quote) => {
                    match market
                        .clone()
                        .with_bond_quote(&id, quote.value, quote.measure)
                    {
                        Ok(bound) => {
                            market = bound;
                            ("answered", String::new())
                        }
                        Err(refused) => ("unbound", refused.to_string()),
                    }
                }
            };
            rows.push(("bond_quote", id, status, reason));
        }
        // A quote a source answered is one a refresh asks again.
        let bound: Vec<String> = rows
            .iter()
            .filter(|row| row.2 == "answered")
            .map(|row| row.1.clone())
            .collect();
        if !bound.is_empty() {
            market = market.remembering(&Demand::of_bond_quotes(as_of, bound));
        }
        Ok(market.with_fetch_report(FetchReport { rows }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::statics::conventions::Frequency;
    use crate::statics::daycounts::DayCountFraction;
    use crate::statics::securities::CouponType;
    use jiff::civil::Date;
    use std::sync::Mutex;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    fn stat(id: &str) -> BondStatic {
        BondStatic::new(crate::BondStaticTerms {
            instrument_id: id.into(),
            currency: crate::Currency::USD,
            coupon_rate: 0.045,
            coupon_type: CouponType::Fixed,
            day_count: DayCountFraction::ActActIcma,
            payment_frequency: Frequency::SemiAnnual,
            face_amount: 100.0,
            issue: d(2023, 11, 15),
            maturity: d(2033, 11, 15),
        })
    }

    /// A source over a fixed list of `(asked, static)` answers, recording
    /// every ask it receives.
    struct Desk {
        holds: Vec<(String, BondStatic)>,
        asked: Mutex<Vec<SecurityAsk>>,
        fails: bool,
    }

    impl Desk {
        fn holding(holds: &[(&str, BondStatic)]) -> Self {
            Desk {
                holds: holds
                    .iter()
                    .map(|(id, s)| ((*id).to_owned(), s.clone()))
                    .collect(),
                asked: Mutex::new(Vec::new()),
                fails: false,
            }
        }

        fn asks(&self) -> Vec<Vec<String>> {
            self.asked
                .lock()
                .expect("no poisoned test lock")
                .iter()
                .map(|a| a.ids.clone())
                .collect()
        }
    }

    impl SecuritySource for Desk {
        fn securities(&self, ask: &SecurityAsk) -> Result<SecurityAnswer, SourceError> {
            self.asked
                .lock()
                .expect("no poisoned test lock")
                .push(ask.clone());
            if self.fails {
                return Err(SourceError::Source {
                    source: "Desk".to_owned(),
                    message: "the terminal is down".to_owned(),
                });
            }
            Ok(self
                .holds
                .iter()
                .filter(|(id, _)| ask.ids.contains(id))
                .cloned()
                .collect::<Vec<_>>()
                .into())
        }
    }

    const A: &str = "US0000000001";
    const B: &str = "US0000000002";

    #[test]
    fn the_ask_states_the_markets_date_whether_or_not_quotes_are_wanted() {
        let day = d(2025, 5, 20);
        let desk = Desk::holding(&[(A, stat(A))]);
        MarketContext::new(day)
            .with_securities_from(&[A], &desk, false)
            .expect("answered");
        MarketContext::undated()
            .with_securities_from(&[A], &desk, false)
            .expect("answered");
        let asked = desk.asked.lock().expect("no poisoned test lock");
        assert_eq!(
            (asked[0].quotes_as_of, asked[0].names_as_of),
            (None, Some(day)),
            "a name that moves is read on the market's day"
        );
        assert_eq!(asked[1].names_as_of, None, "an undated market has no day");
    }

    #[test]
    fn a_full_answer_fills_the_master() {
        let desk = Desk::holding(&[(A, stat(A)), (B, stat(B))]);
        let market = MarketContext::undated()
            .with_securities_from(&[A, B], &desk, false)
            .expect("both answered");
        assert_eq!(market.security(A).expect("held"), stat(A));
        assert_eq!(market.security(B).expect("held"), stat(B));
        assert_eq!(desk.asks(), [[A.to_owned(), B.to_owned()]]);
    }

    #[test]
    fn a_partial_answer_names_every_unanswered_identifier() {
        let desk = Desk::holding(&[(A, stat(A))]);
        let refused =
            MarketContext::undated().with_securities_from(&[A, B, "US0000000003"], &desk, false);
        assert_eq!(
            refused.err(),
            Some(SecurityFillError::Unanswered(vec![
                B.to_owned(),
                "US0000000003".to_owned()
            ]))
        );
    }

    #[test]
    fn only_missing_identifiers_are_asked() {
        let desk = Desk::holding(&[(A, stat(A)), (B, stat(B))]);
        let market = MarketContext::undated()
            .with_securities([stat(A)])
            .expect("no conflict")
            .with_securities_from(&[A, B, B], &desk, false)
            .expect("answered");
        assert_eq!(desk.asks(), [[B.to_owned()]]);
        assert!(market.has(crate::market::store::MarketKind::Security, B));
    }

    #[test]
    fn a_held_alias_is_not_asked() {
        let desk = Desk::holding(&[]);
        let market = MarketContext::undated()
            .with_securities([stat(A).with_aliases(["UST 4.5 2033"])])
            .expect("no conflict")
            .with_securities_from(&["UST 4.5 2033", A], &desk, false)
            .expect("nothing to ask");
        assert!(desk.asks().is_empty(), "every identifier was already held");
        assert_eq!(market.contents(), [("security", A.to_owned())]);
    }

    #[test]
    fn an_answer_under_another_identifier_is_matched_and_remembered() {
        // Asked by ticker, answered with an ISIN-keyed static that does not
        // list the ticker: the security is held under the ISIN, found by the
        // ticker, and the ticker is not asked a second time.
        let ticker = "UST 4.5 2033";
        let desk = Desk::holding(&[(ticker, stat(A))]);
        let market = MarketContext::undated()
            .with_securities_from(&[ticker], &desk, false)
            .expect("answered");
        assert_eq!(market.contents(), [("security", A.to_owned())]);
        assert_eq!(market.security(ticker).expect("held").instrument_id, A);
        let again = market
            .with_securities_from(&[ticker], &desk, false)
            .expect("already held");
        assert_eq!(desk.asks().len(), 1);
        assert!(again.has(crate::market::store::MarketKind::Security, ticker));
    }

    #[test]
    fn an_invalid_answer_is_refused_by_identifier() {
        let mut inverted = stat(B);
        inverted.maturity = d(2020, 1, 1);
        let desk = Desk::holding(&[(A, stat(A)), (B, inverted)]);
        let refused = MarketContext::undated().with_securities_from(&[A, B], &desk, false);
        match refused {
            Err(SecurityFillError::Invalid(e)) => {
                assert_eq!(e.instrument_id, B);
                assert!(e.to_string().contains(B), "{e}");
            }
            other => panic!("expected an invalid static, got {other:?}"),
        }
    }

    #[test]
    fn a_failing_source_is_a_source_error_not_a_gap() {
        let mut desk = Desk::holding(&[(A, stat(A))]);
        desk.fails = true;
        let refused = MarketContext::undated().with_securities_from(&[A], &desk, false);
        assert!(
            matches!(
                refused,
                Err(SecurityFillError::Source(SourceError::Source { ref source, .. }))
                    if source == "Desk"
            ),
            "{refused:?}"
        );
    }

    #[test]
    fn an_answer_claiming_a_held_identifier_is_refused() {
        // The source answers B with a static that also claims A's alias.
        let desk = Desk::holding(&[(B, stat(B).with_aliases(["SHARED"]))]);
        let refused = MarketContext::undated()
            .with_securities([stat(A).with_aliases(["SHARED"])])
            .expect("no conflict")
            .with_securities_from(&[B], &desk, false);
        assert!(
            matches!(refused, Err(SecurityFillError::Conflict(ref c)) if c.held == A),
            "{refused:?}"
        );
    }

    #[test]
    fn the_port_is_carried_by_a_data_source() {
        use crate::market::source::{DataSource, Demand, MarketData, MarketDataSource};
        use std::sync::Arc;

        struct NoData;
        impl MarketDataSource for NoData {
            fn fetch(&self, _: &Demand, _: Date) -> Result<MarketData, SourceError> {
                Ok(MarketData::default())
            }
        }

        let bare = DataSource::new(Arc::new(NoData));
        assert!(bare.securities().is_none());
        let serving = bare.with_securities(Arc::new(Desk::holding(&[(A, stat(A))])));
        let port = serving.securities().expect("the port");
        let market = MarketContext::undated()
            .with_securities_from(&[A], port, false)
            .expect("answered");
        assert!(market.has(crate::market::store::MarketKind::Security, A));
    }
}
