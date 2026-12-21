//! Closed-vocabulary string parsing — the single spelling contract every enum a
//! caller names by string routes through.
//!
//! A *vocabulary* is a closed set the caller selects from by name (`"straight"`,
//! `"one_sided"`, `"nelson_siegel"`), as opposed to an open identifier such as a
//! currency or an ISIN. Rust and Python share the accepted spellings and aliases.
//!
//! [`impl_vocabulary!`] generates `code()` and [`FromStr`](std::str::FromStr)
//! from one variant-to-spelling mapping, so the accepted set and the error
//! message that advertises it are derived from the same list and cannot drift.
//!
//! # Normalization
//!
//! The normalization is deliberately aggressive: it upper-cases and *removes* `_`,
//! `-`, and whitespace, so `"spread_exclusive"`, `"spreadexclusive"` and
//! `"spread-exclusive"` are one spelling. That covers both plain
//! upper-casing and separator rewriting, so a spelling in either style parses.
//!
//! It is **not** used by the FpML code enums ([`DayCountFraction`], and the
//! conventions in [`statics::conventions`]): their codes are punctuated
//! (`"ACT/365.FIXED"`, `"30E/360.ISDA"`) and already have hand-written parsers
//! whose behavior is pinned by the FpML schemes.
//!
//! # Listing is not normalization
//!
//! That carve-out is about the normalization alone. Naming the accepted set on
//! rejection and folding a spelling before matching are **separate
//! obligations**, and a vocabulary that declines the second still owes the
//! first: `"ACT/365"` must not be folded into `"ACT/365.FIXED"`, and must still
//! be told that `"ACT/365.FIXED"` is what it was one character away from.
//!
//! So [`VocabularyParseError`] is deliberately reachable without
//! [`impl_vocabulary!`]. A hand-written [`FromStr`](std::str::FromStr) declares
//! its own `ACCEPTED` and returns one of these, keeping its punctuated matching
//! and gaining the message. The macro is the way to get *both* obligations from
//! one list; the error type alone is the way to get *listing only*.
//!
//! The cost of that seam is that a hand-maintained `ACCEPTED` can drift from the
//! `match` beside it — the same duplication, moved one file closer. That is what
//! `tests/closed_vocabulary.rs` exists to catch: it parses every advertised
//! spelling of every vocabulary in the crate, hand-written ones included.
//!
//! # Vocabularies the macros cannot declare
//!
//! A vocabulary with a member that carries values — a stub rule that names two
//! indices, an interpolation scheme with a tension — cannot be a list of unit
//! variants, so its `FromStr` is written by hand. It still matches with
//! [`eq_normalized`], still declares `ACCEPTED`, and still rejects with a
//! [`VocabularyParseError`]: the rule a caller meets is one rule, whichever
//! way the parser was produced. A word standing beside a number — `"Market"`
//! where a correlation is otherwise given — is matched the same way.
//!
//! [`DayCountFraction`]: crate::statics::daycounts::DayCountFraction
//! [`statics::conventions`]: crate::statics::conventions

/// Normalizes a vocabulary spelling for comparison: ASCII-upper-cased, with
/// `_`, `-`, and ASCII whitespace removed.
///
/// Comparing normalized forms is what makes `"one_sided"`, `"onesided"` and
/// `"one-sided"` the same spelling without listing each as an alias. Genuine
/// abbreviations (`"ns"` for `"nelson_siegel"`, `"bps"` for `"basis_points"`)
/// are not derivable this way and are declared as explicit aliases.
///
/// Only the tests build the string: matching goes through [`eq_normalized`],
/// which this states the meaning of.
#[cfg(test)]
pub(crate) fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c == '_' || c == '-' || c.is_ascii_whitespace() {
            continue;
        }
        out.push(c.to_ascii_uppercase());
    }
    out
}

/// Compares a caller's spelling against a canonical code, folding case and
/// nothing else — the rule for codes whose punctuation an external scheme
/// pins.
pub(crate) fn eq_code(input: &str, canonical: &str) -> bool {
    input.eq_ignore_ascii_case(canonical)
}

/// Compares a caller's spelling against a canonical name under `normalize`,
/// without building either string.
///
/// Byte-wise is exact on UTF-8: `normalize` drops and folds only ASCII, and no
/// byte of a multi-byte character is ASCII.
pub(crate) fn eq_normalized(input: &str, canonical: &str) -> bool {
    fn folded(s: &str) -> impl Iterator<Item = u8> + '_ {
        s.bytes()
            .filter(|b| !matches!(b, b'_' | b'-') && !b.is_ascii_whitespace())
            .map(|b| b.to_ascii_uppercase())
    }
    folded(input).eq(folded(canonical))
}

/// Error parsing a closed vocabulary from a string.
///
/// Carries the accepted spellings so the message can list them; the list comes
/// from the same declaration that built the parser, so a message can never omit
/// an accepted value or advertise a rejected one.
///
/// # Listing, shape, and both
///
/// Not every vocabulary a caller names by string is finite, and the ones that
/// are not still owe the caller a message that corrects the common mistake.
/// Three shapes, and every rejection in the crate is one of them:
///
/// | Constructor | Accepted set | Message |
/// |---|---|---|
/// | [`new`](Self::new) | closed | lists it |
/// | [`new`](Self::new) + [`with_tail`](Self::with_tail) | closed names plus an open tail | lists the names, then names the tail's form |
/// | [`of_form`](Self::of_form) | too large to read | names the form only |
///
/// A rejection carrying neither a list nor a form is refused by
/// `tests/closed_vocabulary.rs`, which is what makes the third column a
/// promise rather than a habit. [`of_form`](Self::of_form) is not an escape
/// from listing: it is for an identifier space with a stated form, where
/// enumerating would bury the correction — a currency code rejected for its
/// case wants to be told about case, not handed ISO 4217.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VocabularyParseError {
    vocabulary: &'static str,
    input: String,
    accepted: &'static [&'static str],
    form: Option<&'static str>,
}

impl VocabularyParseError {
    /// Builds a parse error from the vocabulary's label, the offending input,
    /// and the full accepted set.
    pub fn new(vocabulary: &'static str, input: &str, accepted: &'static [&'static str]) -> Self {
        Self {
            vocabulary,
            input: input.to_string(),
            accepted,
            form: None,
        }
    }

    /// Adds the open tail to a listing rejection: the vocabulary accepts its
    /// listed names *and* a shape — a frequency, which takes its variant names
    /// and any period code; a roll convention, which takes its names and any day
    /// of the month. `form` describes the tail and renders after the list.
    #[must_use]
    pub fn with_tail(mut self, form: &'static str) -> Self {
        self.form = Some(form);
        self
    }

    /// Builds a parse error for a vocabulary too large to enumerate usefully,
    /// carrying the expected form instead of a list.
    ///
    /// `form` SHALL state the shape well enough to correct the common mistake:
    /// a currency code rejected for its case says that codes are upper-case.
    pub fn of_form(vocabulary: &'static str, input: &str, form: &'static str) -> Self {
        Self {
            vocabulary,
            input: input.to_string(),
            accepted: &[],
            form: Some(form),
        }
    }

    /// The spelling that failed to parse.
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Every spelling this vocabulary accepts, empty where the set is carried
    /// as a [form](Self::form) instead.
    pub fn accepted(&self) -> &'static [&'static str] {
        self.accepted
    }

    /// The shape of what this vocabulary accepts beyond its listed spellings,
    /// or `None` where the list is the whole of it.
    pub fn form(&self) -> Option<&'static str> {
        self.form
    }

    /// The vocabulary's label, as it appears in the message.
    pub fn vocabulary(&self) -> &'static str {
        self.vocabulary
    }
}

impl std::fmt::Display for VocabularyParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown {} {:?}; expected ", self.vocabulary, self.input)?;
        match (self.accepted.is_empty(), self.form) {
            (true, Some(form)) => write!(f, "{form}"),
            (false, Some(form)) => write!(f, "one of: {}, or {form}", self.accepted.join(", ")),
            (false, None) => write!(f, "one of: {}", self.accepted.join(", ")),
            // Refused by `tests/closed_vocabulary.rs`; rendered rather than
            // panicked so a message never becomes the failure it describes.
            (true, None) => write!(f, "a value this vocabulary declares nowhere"),
        }
    }
}

impl std::error::Error for VocabularyParseError {}

/// Generates `code()` and [`FromStr`](std::str::FromStr) for a closed-vocabulary
/// enum from one variant-to-spelling mapping.
///
/// The first spelling of each variant is its canonical `code()`; any further
/// spellings are accepted aliases. Matching is on `normalize`d forms, so
/// separator and case variants need not be listed. The generated
/// `ACCEPTED` associated constant is what the error message lists, so the parser
/// and its advertisement are the same list.
///
/// ```ignore
/// impl_vocabulary! {
///     ResetCompounding, "reset compounding";
///     SpreadExclusive => "SpreadExclusive";
///     Straight        => "Straight";
/// }
/// ```
macro_rules! impl_vocabulary {
    (
        $ty:ty, $label:literal;
        $( $variant:ident => $canonical:literal $(, [ $($alias:literal),+ $(,)? ])? ; )+
    ) => {
        impl $ty {
            /// The canonical code for this variant; round-trips through
            /// [`FromStr`](std::str::FromStr).
            pub fn code(self) -> &'static str {
                match self {
                    $( <$ty>::$variant => $canonical, )+
                }
            }

            /// Every spelling this vocabulary accepts, canonical forms first.
            ///
            /// Matching additionally ignores case and `_`/`-`/whitespace — see
            /// `normalize` in `core::vocabulary`.
            pub const ACCEPTED: &'static [&'static str] = &[
                $( $canonical, $($($alias,)+)? )+
            ];

            /// Every member, in declaration order.
            #[allow(dead_code, reason = "a reader only some vocabularies' callers need")]
            pub const MEMBERS: &'static [Self] = &[ $( <$ty>::$variant, )+ ];

            /// Every member, in declaration order — the list a caller reads
            /// where a refusal would have named it.
            #[allow(dead_code, reason = "a reader only some vocabularies' callers need")]
            pub fn members() -> &'static [Self] {
                Self::MEMBERS
            }

            /// The member a spelling names: `str::parse` under its own name,
            /// so a class and its core read alike.
            ///
            /// # Errors
            /// A spelling outside the vocabulary, carrying the accepted list.
            #[allow(dead_code, reason = "a reader only some vocabularies' callers need")]
            pub fn parse(
                spelling: &str,
            ) -> ::std::result::Result<Self, $crate::core::vocabulary::VocabularyParseError> {
                spelling.parse()
            }
        }

        /// The canonical code, as [`code`](Self::code) gives it.
        impl ::std::fmt::Display for $ty {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Display::fmt(&self.code(), f)
            }
        }

        impl ::std::str::FromStr for $ty {
            type Err = $crate::core::vocabulary::VocabularyParseError;

            fn from_str(s: &str) -> ::std::result::Result<Self, Self::Err> {
                $(
                    if $crate::core::vocabulary::eq_normalized(s, $canonical)
                        $( $( || $crate::core::vocabulary::eq_normalized(s, $alias) )+ )?
                    {
                        return ::std::result::Result::Ok(<$ty>::$variant);
                    }
                )+
                ::std::result::Result::Err(
                    $crate::core::vocabulary::VocabularyParseError::new(
                        $label, s, <$ty>::ACCEPTED,
                    )
                )
            }
        }
    };
}

/// Generates `ACCEPTED` and [`FromStr`](std::str::FromStr) for a vocabulary
/// whose codes are **punctuated by an external scheme**, from one
/// variant-to-spelling mapping.
///
/// The sibling of [`impl_vocabulary!`], and the reason the two exist separately:
/// this one matches on case-folded equality and nothing else. It does not strip
/// `_`, `-`, or whitespace, so `/` and `.` stay significant and `"ACT/365"` does
/// not become `"ACT/365.FIXED"`. What it does share is the obligation that
/// matters to a caller — the rejection names the accepted set, from the same
/// list the parser matched against.
///
/// Unlike [`impl_vocabulary!`] it does not generate `code()`: these enums render
/// their canonical spelling under rules of their own (`Frequency` returns an
/// owned period code, `RollConvention` carries a day of the month), so `code()`
/// stays hand-written and is held to the list by the round-trip in
/// `tests/closed_vocabulary.rs`.
///
/// Two optional clauses carry the vocabularies whose accepted set is not closed:
///
/// - `form = "…"` — an open tail rendered after the list, for a set that is a
///   list of names *plus* a shape.
/// - `@fallback <expr>` — an `Fn(&str) -> Option<Self>` tried after every
///   listed spelling, which is what parses that tail.
///
/// A vocabulary declaring `fallback` without `form` would advertise a closed set
/// it does not have, so the two are written together.
///
/// ```ignore
/// impl_code_vocabulary! {
///     DayCountFraction, "day count";
///     Act360      => "ACT/360";
///     Act365Fixed => "ACT/365.FIXED";
/// }
/// ```
macro_rules! impl_code_vocabulary {
    // Case-folding match, for codes punctuated by an external scheme.
    (
        $ty:ty, $label:literal $(, form = $form:literal)? ;
        $( $variant:ident => $canonical:literal $(, [ $($alias:literal),+ $(,)? ])? ; )+
        $( @fallback $fallback:expr ; )?
    ) => {
        $crate::core::vocabulary::impl_code_vocabulary! {
            @impl $crate::core::vocabulary::eq_code;
            $ty, $label $(, form = $form)? ;
            $( $variant => $canonical $(, [ $($alias),+ ])? ; )+
            $( @fallback $fallback ; )?
        }
    };

    // Normalizing match, for names carrying no significant punctuation. Used
    // where a vocabulary wants `impl_vocabulary!`'s spelling rule but writes its
    // own `code()` — a frequency renders as an owned period code.
    (
        normalized; $ty:ty, $label:literal $(, form = $form:literal)? ;
        $( $variant:ident => $canonical:literal $(, [ $($alias:literal),+ $(,)? ])? ; )+
        $( @fallback $fallback:expr ; )?
    ) => {
        $crate::core::vocabulary::impl_code_vocabulary! {
            @impl $crate::core::vocabulary::eq_normalized;
            $ty, $label $(, form = $form)? ;
            $( $variant => $canonical $(, [ $($alias),+ ])? ; )+
            $( @fallback $fallback ; )?
        }
    };

    (
        @impl $eq:path;
        $ty:ty, $label:literal $(, form = $form:literal)? ;
        $( $variant:ident => $canonical:literal $(, [ $($alias:literal),+ $(,)? ])? ; )+
        $( @fallback $fallback:expr ; )?
    ) => {
        impl $ty {
            /// Every spelling this vocabulary accepts, canonical forms first.
            pub const ACCEPTED: &'static [&'static str] = &[
                $( $canonical, $($($alias,)+)? )+
            ];

            /// Every named member, in declaration order; a form's open tail is not listed.
            pub const MEMBERS: &'static [Self] = &[ $( <$ty>::$variant, )+ ];

            /// Every member, in declaration order — the list a caller reads
            /// where a refusal would have named it.
            pub fn members() -> &'static [Self] {
                Self::MEMBERS
            }

            /// The member a spelling names: `str::parse` under its own name,
            /// so a class and its core read alike.
            ///
            /// # Errors
            /// A spelling outside the vocabulary, carrying the accepted list.
            pub fn parse(
                spelling: &str,
            ) -> ::std::result::Result<Self, $crate::core::vocabulary::VocabularyParseError> {
                spelling.parse()
            }

            /// The value `s` spells, or `None` — the parse without its error,
            /// so probing a spelling that is not this vocabulary's allocates
            /// nothing.
            pub(crate) fn recognize(s: &str) -> ::std::option::Option<Self> {
                $(
                    if $eq(s, $canonical)
                        $( $( || $eq(s, $alias) )+ )?
                    {
                        return ::std::option::Option::Some(<$ty>::$variant);
                    }
                )+
                $(
                    if let ::std::option::Option::Some(v) = ($fallback)(s) {
                        return ::std::option::Option::Some(v);
                    }
                )?
                ::std::option::Option::None
            }
        }

        /// The canonical code, as [`code`](Self::code) gives it.
        impl ::std::fmt::Display for $ty {
            fn fmt(&self, f: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
                ::std::fmt::Display::fmt(&self.code(), f)
            }
        }

        impl ::std::str::FromStr for $ty {
            type Err = $crate::core::vocabulary::VocabularyParseError;

            fn from_str(s: &str) -> ::std::result::Result<Self, Self::Err> {
                <$ty>::recognize(s).ok_or_else(|| {
                    $crate::core::vocabulary::VocabularyParseError::new(
                        $label, s, <$ty>::ACCEPTED,
                    )
                    $( .with_tail($form) )?
                })
            }
        }
    };
}

pub(crate) use impl_code_vocabulary;
pub(crate) use impl_vocabulary;

#[cfg(test)]
mod tests {
    // `impl_vocabulary!` emits `pub fn code`/`pub const ACCEPTED` because
    // production vocabularies are crate-public API; expanded onto this module's
    // private `Sample` enum they are unreachable, which is the macro's contract,
    // not a leak. The allow sits on the module because an attribute on the macro
    // invocation itself does not reach the expanded items.
    #![allow(unreachable_pub)]

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Sample {
        SpreadExclusive,
        Straight,
    }

    impl_vocabulary! {
        Sample, "sample vocabulary";
        SpreadExclusive => "SpreadExclusive", ["excl"];
        Straight        => "Straight";
    }

    #[test]
    fn normalize_strips_separators_and_case() {
        assert_eq!(normalize("one_sided"), "ONESIDED");
        assert_eq!(normalize("one-sided"), "ONESIDED");
        assert_eq!(normalize("One Sided"), "ONESIDED");
        assert_eq!(normalize("onesided"), "ONESIDED");
    }

    /// The comparison agrees with normalising both sides on every pair of
    /// strings up to three characters over separators, ASCII whitespace,
    /// both cases, and multi-byte characters whose bytes are not ASCII.
    #[test]
    fn eq_normalized_agrees_with_normalize_on_every_short_pair() {
        const ALPHABET: [char; 9] = ['a', 'A', 'b', '_', '-', ' ', '\t', 'é', 'É'];
        let mut strings = vec![String::new()];
        let mut layer = vec![String::new()];
        for _ in 0..3 {
            layer = layer
                .iter()
                .flat_map(|s| ALPHABET.iter().map(move |c| format!("{s}{c}")))
                .collect();
            strings.extend(layer.iter().cloned());
        }
        for a in &strings {
            for b in &strings {
                assert_eq!(
                    eq_normalized(a, b),
                    normalize(a) == normalize(b),
                    "{a:?} vs {b:?}"
                );
            }
        }
    }

    #[test]
    fn separator_and_case_variants_are_one_spelling() {
        for s in [
            "SpreadExclusive",
            "spread_exclusive",
            "spreadexclusive",
            "spread-exclusive",
            "SPREAD EXCLUSIVE",
        ] {
            assert_eq!(s.parse::<Sample>().unwrap(), Sample::SpreadExclusive, "{s}");
        }
    }

    #[test]
    fn explicit_aliases_parse() {
        assert_eq!("excl".parse::<Sample>().unwrap(), Sample::SpreadExclusive);
    }

    #[test]
    fn code_round_trips_through_from_str() {
        for v in [Sample::SpreadExclusive, Sample::Straight] {
            assert_eq!(v.code().parse::<Sample>().unwrap(), v);
        }
    }

    #[test]
    fn rejection_lists_the_accepted_set() {
        let err = "nope".parse::<Sample>().unwrap_err();
        assert_eq!(err.accepted(), Sample::ACCEPTED);
        let msg = err.to_string();
        assert!(msg.contains("SpreadExclusive"), "{msg}");
        assert!(msg.contains("Straight"), "{msg}");
    }
}
