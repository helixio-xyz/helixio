//! Jurisdiction calendars, identified by FpML business-center codes (bare)
//! and qualified `BASE.SUFFIX` market codes.
//!
//! [`BusinessCenter`] is the canonical geographic identity: `code()` emits the
//! FpML `businessCenterScheme` code and `FromStr` parses it back (plus parse-only
//! aliases). [`MarketCalendar`] is the qualified market identity (e.g.
//! `USNY.NYSE`); its `code()` is the qualified string, where the suffix is a
//! helixio-defined market qualifier the FpML scheme cannot express. Both resolve
//! their holiday data through the generated [`super::data::registry`]. Parsing is
//! case-insensitive; `code()` always emits the canonical upper-case form.

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::{Arc, OnceLock};

use super::{Calendar, DataCalendar, data};

/// Error parsing a calendar code or alias.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownBusinessCenter(pub String);

impl std::fmt::Display for UnknownBusinessCenter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "unknown business center: {}; registered centers: {}",
            self.0,
            registered_centers().join(", ")
        )
    }
}

/// One shipped calendar, as the registry lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RegisteredCalendar {
    /// The canonical code a lookup resolves.
    pub code: &'static str,
    /// The centre's name.
    pub name: &'static str,
    /// Weekend mask indexed by `Weekday::to_monday_zero_offset()` (Mon=0 .. Sun=6).
    pub weekend: [bool; 7],
}

/// Every shipped calendar, sorted by code. Read from the registry rather than
/// restated, so the list cannot advertise a centre the lookup would refuse;
/// calendars ingested in the process are not in it.
#[must_use]
pub fn registered_calendars() -> Vec<RegisteredCalendar> {
    let mut rows: Vec<RegisteredCalendar> = data::registry::CODES
        .iter()
        .map(|(code, name, _, weekend)| RegisteredCalendar {
            code,
            name,
            weekend: *weekend,
        })
        .collect();
    rows.sort_unstable_by_key(|r| r.code);
    rows
}

/// The business-center codes the generated registry carries, for a rejection to
/// name.
pub(crate) fn registered_centers() -> Vec<&'static str> {
    registered_calendars().iter().map(|r| r.code).collect()
}

impl std::error::Error for UnknownBusinessCenter {}

/// One registry row and the calendar built from it, on first ask.
type Slot = (
    &'static (&'static str, &'static str, &'static [u32], [bool; 7]),
    OnceLock<Arc<dyn Calendar>>,
);

// Registry-backed calendar cache, keyed by the canonical code string. Each
// code parses its holiday table the first time it is asked for, so a process
// that never reads a centre never pays for its table.
static CACHE: OnceLock<HashMap<&'static str, Slot>> = OnceLock::new();

/// The cached calendar for a canonical registry `code`.
fn calendar_for(code: &str) -> Arc<dyn Calendar> {
    let (entry, built) = CACHE
        .get_or_init(|| {
            data::registry::CODES
                .iter()
                .map(|entry| (entry.0, (entry, OnceLock::new())))
                .collect()
        })
        .get(code)
        .expect("registry contains every canonical code");
    Arc::clone(built.get_or_init(|| {
        let (code, _, holidays, weekmask) = **entry;
        Arc::new(DataCalendar::from_table(code, holidays, weekmask))
    }))
}

/// A jurisdiction settlement calendar, identified by its canonical FpML
/// business-center code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum BusinessCenter {
    /// `EUTA`.
    Euta,
    /// `GBLO`.
    Gblo,
    /// `USNY`.
    Usny,
    /// `DEFR`.
    Defr,
    /// `JPTO`.
    Jpto,
    /// `CHZU`.
    Chzu,
    /// `AUSY`.
    Ausy,
    /// `CATO`.
    Cato,
    /// `FRPA`.
    Frpa,
    /// `SGSI`.
    Sgsi,
    /// `HKHK`.
    Hkhk,
    /// `KRSE`.
    Krse,
    /// `BRBD`.
    Brbd,
    /// `BRSP`.
    Brsp,
    /// `CNSH`.
    Cnsh,
    /// `MXMC`.
    Mxmc,
    /// `INMU`.
    Inmu,
    /// `NZAU`.
    Nzau,
    /// `NZWE`.
    Nzwe,
    /// `NZBD`.
    Nzbd,
    /// `ZAJO`.
    Zajo,
    /// `SEST`.
    Sest,
    /// `NOOS`.
    Noos,
    /// `DKCO`.
    Dkco,
    /// `CZPR`.
    Czpr,
    /// `HUBU`.
    Hubu,
    /// `PLWA`.
    Plwa,
    /// `THBA`.
    Thba,
    /// `ARBA`.
    Arba,
    /// `ATVI`.
    Atvi,
    /// `BWGA`.
    Bwga,
    /// `CLSA`.
    Clsa,
    /// `FIHE`.
    Fihe,
    /// `ISRE`.
    Isre,
    /// `IDJA`.
    Idja,
    /// `ILTA`.
    Ilta,
    /// `ITMI`.
    Itmi,
    /// `ROBU`.
    Robu,
    /// `SARI`.
    Sari,
    /// `SKBR`.
    Skbr,
    /// `TWTA`.
    Twta,
    /// `TRIS`.
    Tris,
    /// `UAKI`.
    Uaki,
    /// `COBO`.
    Cobo,
    /// `PELI`.
    Peli,
    /// `UYMO`.
    Uymo,
    /// `CRSJ`.
    Crsj,
    /// `DOSD`.
    Dosd,
    /// `PHMA`.
    Phma,
    /// `MYKL`.
    Mykl,
    /// `VNHA`.
    Vnha,
    /// `KZAL`.
    Kzal,
    /// `AZBA`.
    Azba,
    /// `UZTA`.
    Uzta,
    /// `EGCA`.
    Egca,
    /// `NGLA`.
    Ngla,
    /// `GHAC`.
    Ghac,
    /// `KENA`.
    Kena,
    /// `UGKA`.
    Ugka,
    /// `ZMLU`.
    Zmlu,
    /// `AOLU`.
    Aolu,
    /// `MZMA`.
    Mzma,
    /// `DZAL`.
    Dzal,
    /// `MARA`.
    Mara,
    /// `SNDA`.
    Snda,
}

impl BusinessCenter {
    /// The canonical FpML business-center code.
    pub fn code(self) -> &'static str {
        match self {
            BusinessCenter::Euta => "EUTA",
            BusinessCenter::Gblo => "GBLO",
            BusinessCenter::Usny => "USNY",
            BusinessCenter::Defr => "DEFR",
            BusinessCenter::Jpto => "JPTO",
            BusinessCenter::Chzu => "CHZU",
            BusinessCenter::Ausy => "AUSY",
            BusinessCenter::Cato => "CATO",
            BusinessCenter::Frpa => "FRPA",
            BusinessCenter::Sgsi => "SGSI",
            BusinessCenter::Hkhk => "HKHK",
            BusinessCenter::Krse => "KRSE",
            BusinessCenter::Brbd => "BRBD",
            BusinessCenter::Brsp => "BRSP",
            BusinessCenter::Cnsh => "CNSH",
            BusinessCenter::Mxmc => "MXMC",
            BusinessCenter::Inmu => "INMU",
            BusinessCenter::Nzau => "NZAU",
            BusinessCenter::Nzwe => "NZWE",
            BusinessCenter::Nzbd => "NZBD",
            BusinessCenter::Zajo => "ZAJO",
            BusinessCenter::Sest => "SEST",
            BusinessCenter::Noos => "NOOS",
            BusinessCenter::Dkco => "DKCO",
            BusinessCenter::Czpr => "CZPR",
            BusinessCenter::Hubu => "HUBU",
            BusinessCenter::Plwa => "PLWA",
            BusinessCenter::Thba => "THBA",
            BusinessCenter::Arba => "ARBA",
            BusinessCenter::Atvi => "ATVI",
            BusinessCenter::Bwga => "BWGA",
            BusinessCenter::Clsa => "CLSA",
            BusinessCenter::Fihe => "FIHE",
            BusinessCenter::Isre => "ISRE",
            BusinessCenter::Idja => "IDJA",
            BusinessCenter::Ilta => "ILTA",
            BusinessCenter::Itmi => "ITMI",
            BusinessCenter::Robu => "ROBU",
            BusinessCenter::Sari => "SARI",
            BusinessCenter::Skbr => "SKBR",
            BusinessCenter::Twta => "TWTA",
            BusinessCenter::Tris => "TRIS",
            BusinessCenter::Uaki => "UAKI",
            BusinessCenter::Cobo => "COBO",
            BusinessCenter::Peli => "PELI",
            BusinessCenter::Uymo => "UYMO",
            BusinessCenter::Crsj => "CRSJ",
            BusinessCenter::Dosd => "DOSD",
            BusinessCenter::Phma => "PHMA",
            BusinessCenter::Mykl => "MYKL",
            BusinessCenter::Vnha => "VNHA",
            BusinessCenter::Kzal => "KZAL",
            BusinessCenter::Azba => "AZBA",
            BusinessCenter::Uzta => "UZTA",
            BusinessCenter::Egca => "EGCA",
            BusinessCenter::Ngla => "NGLA",
            BusinessCenter::Ghac => "GHAC",
            BusinessCenter::Kena => "KENA",
            BusinessCenter::Ugka => "UGKA",
            BusinessCenter::Zmlu => "ZMLU",
            BusinessCenter::Aolu => "AOLU",
            BusinessCenter::Mzma => "MZMA",
            BusinessCenter::Dzal => "DZAL",
            BusinessCenter::Mara => "MARA",
            BusinessCenter::Snda => "SNDA",
        }
    }

    /// The settlement calendar for this center: the one ingested under its
    /// code, if any, else the cached shipped table.
    pub fn calendar(self) -> Arc<dyn Calendar> {
        super::lookup::bound(self.code()).unwrap_or_else(|| calendar_for(self.code()))
    }
}

impl FromStr for BusinessCenter {
    type Err = UnknownBusinessCenter;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim().to_ascii_uppercase().as_str() {
            "EUTA" | "TARGET" | "EU" | "EUTG" => BusinessCenter::Euta,
            "GBLO" | "LON" | "UK" | "GB" => BusinessCenter::Gblo,
            "USNY" | "NYC" | "US" | "US-SETTLEMENT" => BusinessCenter::Usny,
            "DEFR" | "FRA" | "GER" | "DE" => BusinessCenter::Defr,
            "JPTO" | "TOK" | "TOKYO" | "JPN" | "JP" => BusinessCenter::Jpto,
            "CHZU" | "ZRH" | "ZURICH" | "SWI" | "CH" => BusinessCenter::Chzu,
            "AUSY" | "SYD" | "AUS" | "AU" => BusinessCenter::Ausy,
            "CATO" | "TOR" | "CAN" | "CA" => BusinessCenter::Cato,
            "FRPA" | "PAR" | "PARIS" | "FR" => BusinessCenter::Frpa,
            "SGSI" | "SGP" | "SING" | "SG" => BusinessCenter::Sgsi,
            "HKHK" | "HKG" | "HK" => BusinessCenter::Hkhk,
            "KRSE" | "SEL" | "SEOUL" | "KR" => BusinessCenter::Krse,
            "BRBD" | "BR" | "BRA" => BusinessCenter::Brbd,
            "BRSP" | "SAO" | "BOVESPA" | "B3" => BusinessCenter::Brsp,
            "CNSH" | "SSE" | "SHANGHAI" | "CN" => BusinessCenter::Cnsh,
            "MXMC" | "MEX" | "MX" => BusinessCenter::Mxmc,
            "INMU" | "BOM" | "MUMBAI" | "IND" | "IN" => BusinessCenter::Inmu,
            "NZAU" | "AKL" => BusinessCenter::Nzau,
            "NZWE" | "WLG" => BusinessCenter::Nzwe,
            "NZBD" | "NZL" | "NZ" => BusinessCenter::Nzbd,
            "ZAJO" | "JNB" | "JHB" | "ZA" | "ZAF" => BusinessCenter::Zajo,
            "SEST" | "STO" | "STOCKHOLM" | "SWE" | "SE" => BusinessCenter::Sest,
            "NOOS" | "OSL" | "OSLO" | "NOR" | "NO" => BusinessCenter::Noos,
            "DKCO" | "CPH" | "COPENHAGEN" | "DEN" | "DK" => BusinessCenter::Dkco,
            "CZPR" | "PRG" | "PRAGUE" | "CZ" => BusinessCenter::Czpr,
            "HUBU" | "BUD" | "BUDAPEST" | "HU" => BusinessCenter::Hubu,
            "PLWA" | "WAW" | "WARSAW" | "PL" => BusinessCenter::Plwa,
            "THBA" | "BKK" | "BANGKOK" | "TH" => BusinessCenter::Thba,
            "ARBA" | "BUE" | "BA" | "AR" => BusinessCenter::Arba,
            "ATVI" | "VIE" | "VIENNA" | "AT" => BusinessCenter::Atvi,
            "BWGA" | "GABORONE" | "BW" => BusinessCenter::Bwga,
            "CLSA" | "SCL" | "SANTIAGO" | "CL" => BusinessCenter::Clsa,
            "FIHE" | "HEL" | "HELSINKI" | "FI" => BusinessCenter::Fihe,
            "ISRE" | "REK" | "REYKJAVIK" | "IS" => BusinessCenter::Isre,
            "IDJA" | "JKT" | "JAKARTA" | "ID" => BusinessCenter::Idja,
            "ILTA" | "TLV" | "TELAVIV" | "IL" => BusinessCenter::Ilta,
            "ITMI" | "MIL" | "MILAN" | "IT" => BusinessCenter::Itmi,
            "ROBU" | "BUH" | "BUCHAREST" | "RO" => BusinessCenter::Robu,
            "SARI" | "RUH" | "RIYADH" | "SA" => BusinessCenter::Sari,
            "SKBR" | "BTS" | "BRATISLAVA" | "SK" => BusinessCenter::Skbr,
            "TWTA" | "TPE" | "TAIPEI" | "TW" => BusinessCenter::Twta,
            "TRIS" | "IST" | "ISTANBUL" | "TR" => BusinessCenter::Tris,
            "UAKI" | "IEV" | "KIEV" | "KYIV" | "UA" => BusinessCenter::Uaki,
            "COBO" | "BOG" | "BOGOTA" | "CO" => BusinessCenter::Cobo,
            "PELI" | "LIM" | "LIMA" | "PE" => BusinessCenter::Peli,
            "UYMO" | "MVD" | "MONTEVIDEO" | "UY" => BusinessCenter::Uymo,
            "CRSJ" | "SJO" | "SANJOSE" | "CR" => BusinessCenter::Crsj,
            "DOSD" | "SDQ" | "SANTODOMINGO" | "DO" => BusinessCenter::Dosd,
            "PHMA" | "MNL" | "MANILA" | "PH" => BusinessCenter::Phma,
            "MYKL" | "KUL" | "KUALALUMPUR" | "MY" => BusinessCenter::Mykl,
            "VNHA" | "HAN" | "HANOI" | "VN" => BusinessCenter::Vnha,
            "KZAL" | "ALA" | "ALMATY" | "KZ" => BusinessCenter::Kzal,
            "AZBA" | "GYD" | "BAKU" | "AZ" => BusinessCenter::Azba,
            "UZTA" | "TAS" | "TASHKENT" | "UZ" => BusinessCenter::Uzta,
            "EGCA" | "CAI" | "CAIRO" | "EG" => BusinessCenter::Egca,
            "NGLA" | "LOS" | "LAGOS" | "NG" => BusinessCenter::Ngla,
            "GHAC" | "ACC" | "ACCRA" | "GH" => BusinessCenter::Ghac,
            "KENA" | "NBO" | "NAIROBI" | "KE" => BusinessCenter::Kena,
            "UGKA" | "KLA" | "KAMPALA" | "UG" => BusinessCenter::Ugka,
            "ZMLU" | "LUN" | "LUSAKA" | "ZM" => BusinessCenter::Zmlu,
            "AOLU" | "LAD" | "LUANDA" | "AO" => BusinessCenter::Aolu,
            "MZMA" | "MPM" | "MAPUTO" | "MZ" => BusinessCenter::Mzma,
            "DZAL" | "ALG" | "ALGIERS" | "DZ" => BusinessCenter::Dzal,
            "MARA" | "RBA" | "RABAT" | "MA" => BusinessCenter::Mara,
            "SNDA" | "DKR" | "DAKAR" | "SN" => BusinessCenter::Snda,
            _ => return Err(UnknownBusinessCenter(s.to_string())),
        })
    }
}

/// A qualified `BASE.SUFFIX` market calendar (e.g. `USNY.NYSE`). The base is an
/// FpML business-center code; the suffix is a helixio-defined market qualifier
/// the FpML scheme cannot express.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MarketCalendar {
    /// `USNY.NYSE`.
    UsnyNyse,
    /// `USNY.SOFR`.
    UsnySofr,
    /// `USNY.FED`.
    UsnyFed,
    /// `USNY.GOVBOND`.
    UsnyGovbond,
    /// `USNY.NERC`.
    UsnyNerc,
    /// `GBLO.LME`.
    GbloLme,
    /// `DEFR.XETRA`.
    DefrXetra,
    /// `DEFR.EUREX`.
    DefrEurex,
    /// `CATO.TSX`.
    CatoTsx,
    /// `KRSE.KRX`.
    KrseKrx,
    /// `PLWA.WSE`.
    PlwaWse,
    /// `CNSH.IB`.
    CnshIb,
    /// `GBLO.WMR` — the days the 10:00 London FX spot fixing is published.
    GbloWmr,
    /// `EGCA.NDF` — Cairo business days falling Monday to Thursday.
    EgcaNdf,
}

impl MarketCalendar {
    /// The canonical qualified code (FpML base + helixio market suffix).
    pub fn code(self) -> &'static str {
        match self {
            MarketCalendar::UsnyNyse => "USNY.NYSE",
            MarketCalendar::UsnySofr => "USNY.SOFR",
            MarketCalendar::UsnyFed => "USNY.FED",
            MarketCalendar::UsnyGovbond => "USNY.GOVBOND",
            MarketCalendar::UsnyNerc => "USNY.NERC",
            MarketCalendar::GbloLme => "GBLO.LME",
            MarketCalendar::DefrXetra => "DEFR.XETRA",
            MarketCalendar::DefrEurex => "DEFR.EUREX",
            MarketCalendar::CatoTsx => "CATO.TSX",
            MarketCalendar::KrseKrx => "KRSE.KRX",
            MarketCalendar::PlwaWse => "PLWA.WSE",
            MarketCalendar::CnshIb => "CNSH.IB",
            MarketCalendar::GbloWmr => "GBLO.WMR",
            MarketCalendar::EgcaNdf => "EGCA.NDF",
        }
    }

    /// The calendar for this market: the one ingested under its code, if any,
    /// else the cached shipped table.
    pub fn calendar(self) -> Arc<dyn Calendar> {
        super::lookup::bound(self.code()).unwrap_or_else(|| calendar_for(self.code()))
    }
}

impl FromStr for MarketCalendar {
    type Err = UnknownBusinessCenter;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.trim().to_ascii_uppercase().as_str() {
            "USNY.NYSE" | "NYSE" => MarketCalendar::UsnyNyse,
            "USNY.SOFR" | "SOFR" => MarketCalendar::UsnySofr,
            "USNY.FED" | "FED" | "FRB" => MarketCalendar::UsnyFed,
            // FpML `USGS` (business-center scheme 9-4): "U.S. Government
            // Securities Business Day", the government-bond market's days.
            "USNY.GOVBOND" | "GOVBOND" | "USGOV" | "USGS" => MarketCalendar::UsnyGovbond,
            "USNY.NERC" | "NERC" => MarketCalendar::UsnyNerc,
            "GBLO.LME" | "LME" | "METALS" => MarketCalendar::GbloLme,
            "DEFR.XETRA" | "XETRA" => MarketCalendar::DefrXetra,
            "DEFR.EUREX" | "EUREX" => MarketCalendar::DefrEurex,
            "CATO.TSX" | "TSX" => MarketCalendar::CatoTsx,
            "KRSE.KRX" | "KRX" => MarketCalendar::KrseKrx,
            "PLWA.WSE" | "WSE" => MarketCalendar::PlwaWse,
            // FpML `CNBE` (business-center scheme 9-4, "Beijing, China"):
            // read as the national interbank calendar, as the CNY FR007 index
            // row reads its Beijing fixing days (statics/indices/term.rs).
            "CNSH.IB" | "IB" | "CNBE" => MarketCalendar::CnshIb,
            "GBLO.WMR" | "WMR" => MarketCalendar::GbloWmr,
            "EGCA.NDF" => MarketCalendar::EgcaNdf,
            _ => return Err(UnknownBusinessCenter(s.to_string())),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::Date;

    fn d(y: i32, m: u32, day: u32) -> Date {
        crate::dates::from_ymd(y, m, day).unwrap()
    }

    const BARE: [BusinessCenter; 65] = [
        BusinessCenter::Euta,
        BusinessCenter::Gblo,
        BusinessCenter::Usny,
        BusinessCenter::Defr,
        BusinessCenter::Jpto,
        BusinessCenter::Chzu,
        BusinessCenter::Ausy,
        BusinessCenter::Cato,
        BusinessCenter::Frpa,
        BusinessCenter::Sgsi,
        BusinessCenter::Hkhk,
        BusinessCenter::Krse,
        BusinessCenter::Brbd,
        BusinessCenter::Brsp,
        BusinessCenter::Cnsh,
        BusinessCenter::Mxmc,
        BusinessCenter::Inmu,
        BusinessCenter::Nzau,
        BusinessCenter::Nzwe,
        BusinessCenter::Nzbd,
        BusinessCenter::Zajo,
        BusinessCenter::Sest,
        BusinessCenter::Noos,
        BusinessCenter::Dkco,
        BusinessCenter::Czpr,
        BusinessCenter::Hubu,
        BusinessCenter::Plwa,
        BusinessCenter::Thba,
        BusinessCenter::Arba,
        BusinessCenter::Atvi,
        BusinessCenter::Bwga,
        BusinessCenter::Clsa,
        BusinessCenter::Fihe,
        BusinessCenter::Isre,
        BusinessCenter::Idja,
        BusinessCenter::Ilta,
        BusinessCenter::Itmi,
        BusinessCenter::Robu,
        BusinessCenter::Sari,
        BusinessCenter::Skbr,
        BusinessCenter::Twta,
        BusinessCenter::Tris,
        BusinessCenter::Uaki,
        BusinessCenter::Cobo,
        BusinessCenter::Peli,
        BusinessCenter::Uymo,
        BusinessCenter::Crsj,
        BusinessCenter::Dosd,
        BusinessCenter::Phma,
        BusinessCenter::Mykl,
        BusinessCenter::Vnha,
        BusinessCenter::Kzal,
        BusinessCenter::Azba,
        BusinessCenter::Uzta,
        BusinessCenter::Egca,
        BusinessCenter::Ngla,
        BusinessCenter::Ghac,
        BusinessCenter::Kena,
        BusinessCenter::Ugka,
        BusinessCenter::Zmlu,
        BusinessCenter::Aolu,
        BusinessCenter::Mzma,
        BusinessCenter::Dzal,
        BusinessCenter::Mara,
        BusinessCenter::Snda,
    ];
    const MKT: [MarketCalendar; 14] = [
        MarketCalendar::UsnyNyse,
        MarketCalendar::UsnySofr,
        MarketCalendar::UsnyFed,
        MarketCalendar::UsnyGovbond,
        MarketCalendar::UsnyNerc,
        MarketCalendar::GbloLme,
        MarketCalendar::DefrXetra,
        MarketCalendar::DefrEurex,
        MarketCalendar::CatoTsx,
        MarketCalendar::KrseKrx,
        MarketCalendar::PlwaWse,
        MarketCalendar::CnshIb,
        MarketCalendar::GbloWmr,
        MarketCalendar::EgcaNdf,
    ];

    #[test]
    fn every_bare_code_round_trips_and_has_data() {
        for bc in BARE {
            assert_eq!(bc.code().parse::<BusinessCenter>().unwrap(), bc);
            assert_eq!(bc.calendar().name(), bc.code());
        }
    }

    #[test]
    fn every_market_code_round_trips_and_has_data() {
        for mc in MKT {
            assert_eq!(mc.code().parse::<MarketCalendar>().unwrap(), mc);
            assert_eq!(mc.calendar().name(), mc.code());
        }
    }

    #[test]
    fn aliases_resolve_to_canonical() {
        assert_eq!(
            "nyc".parse::<BusinessCenter>().unwrap(),
            BusinessCenter::Usny
        );
        assert_eq!(
            "tokyo".parse::<BusinessCenter>().unwrap(),
            BusinessCenter::Jpto
        );
        assert_eq!(
            "zurich".parse::<BusinessCenter>().unwrap(),
            BusinessCenter::Chzu
        );
        assert_eq!(
            "zrh".parse::<BusinessCenter>().unwrap(),
            BusinessCenter::Chzu
        );
        for not_an_alias in ["lnd", "trgt", "zrc"] {
            assert!(
                not_an_alias.parse::<BusinessCenter>().is_err(),
                "{not_an_alias} parsed as a business centre"
            );
        }
        // Case-insensitive parse.
        assert_eq!(
            "usny.nyse".parse::<MarketCalendar>().unwrap(),
            MarketCalendar::UsnyNyse
        );
        // The exchange's MIC is not a spelling of it.
        assert!("xnys".parse::<MarketCalendar>().is_err());
        assert_eq!(
            "nyse".parse::<MarketCalendar>().unwrap(),
            MarketCalendar::UsnyNyse
        );
        assert_eq!(MarketCalendar::UsnyNyse.code(), "USNY.NYSE");
    }

    #[test]
    fn unknown_code_errors_without_panic() {
        assert!("NOPE".parse::<BusinessCenter>().is_err());
        assert!("USNY.NOPE".parse::<MarketCalendar>().is_err());
    }

    #[test]
    fn us_markets_diverge() {
        let settle = BusinessCenter::Usny.calendar();
        let nyse = MarketCalendar::UsnyNyse.calendar();
        // Columbus Day: settlement closed, NYSE open.
        assert!(!settle.is_business_day(d(2024, 10, 14)));
        assert!(nyse.is_business_day(d(2024, 10, 14)));
        // Good Friday: NYSE closed, settlement open.
        assert!(!nyse.is_business_day(d(2024, 3, 29)));
        assert!(settle.is_business_day(d(2024, 3, 29)));
    }

    #[test]
    fn jurisdiction_reports_known_holiday() {
        // Japan: New Year 2024-01-01.
        assert!(
            !BusinessCenter::Jpto
                .calendar()
                .is_business_day(d(2024, 1, 1))
        );
    }

    #[test]
    fn new_zealand_centres_hold_their_own_anniversaries() {
        let holiday = |bc: BusinessCenter, date| !bc.calendar().is_business_day(date);
        // Auckland Anniversary is the Monday nearest 29 January, Wellington's
        // the Monday nearest 22 January.
        assert!(holiday(BusinessCenter::Nzau, d(2015, 1, 26)));
        assert!(!holiday(BusinessCenter::Nzau, d(2015, 1, 19)));
        assert!(holiday(BusinessCenter::Nzwe, d(2026, 1, 19)));
        assert!(!holiday(BusinessCenter::Nzwe, d(2026, 1, 26)));
        // The national business day closed for both through 2025, neither after.
        assert!(holiday(BusinessCenter::Nzbd, d(2025, 1, 20)));
        assert!(holiday(BusinessCenter::Nzbd, d(2025, 1, 27)));
        assert!(!holiday(BusinessCenter::Nzbd, d(2026, 1, 19)));
        assert!(!holiday(BusinessCenter::Nzbd, d(2026, 1, 26)));
        // Waitangi Day is national.
        for bc in [
            BusinessCenter::Nzau,
            BusinessCenter::Nzwe,
            BusinessCenter::Nzbd,
        ] {
            assert!(holiday(bc, d(2026, 2, 6)), "{bc:?}");
        }
    }

    #[test]
    fn new_zealand_aliases_resolve_to_their_city() {
        for (alias, bc) in [
            ("AKL", BusinessCenter::Nzau),
            ("WLG", BusinessCenter::Nzwe),
            ("NZ", BusinessCenter::Nzbd),
            ("NZL", BusinessCenter::Nzbd),
        ] {
            assert_eq!(alias.parse::<BusinessCenter>().unwrap(), bc, "{alias}");
        }
    }

    #[test]
    fn repeated_construction_is_cached() {
        let a = BusinessCenter::Euta.calendar();
        let b = BusinessCenter::Euta.calendar();
        assert!(Arc::ptr_eq(&a, &b));
    }
}
