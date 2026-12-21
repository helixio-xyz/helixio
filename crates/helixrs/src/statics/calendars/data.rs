//! Generated jurisdiction holiday tables.
//!
//! Each submodule is emitted by `tools/gen-calendars` and exposes
//! `HOLIDAYS` (sorted `YYYYMMDD` integers) and `WEEKMASK` (`[bool; 7]`,
//! Mon=0 .. Sun=6). Do not edit by hand; regenerate with
//! `tools/gen-calendars/extract_holidays.py`.
//!
//! The tables cover 2000-2198 inclusive, the end of the source's
//! answerable range; a table from the second source ends with
//! 2100, the last year that source classifies, as does a table
//! spliced onto it where the first source's lunar list runs out. Tel Aviv's
//! is the first source's list through its last listed year, continued by rule
//! to the full horizon. A date outside a table's horizon is absent from the
//! set, so a [`super::DataCalendar`] keeps only its weekend mask there.

pub mod registry;

pub mod aolu;
pub mod arba;
pub mod atvi;
pub mod ausy;
pub mod azba;
pub mod brbd;
pub mod brsp;
pub mod bwga;
pub mod cato;
pub mod cato_tsx;
pub mod chzu;
pub mod clsa;
pub mod cnsh;
pub mod cnsh_ib;
pub mod cobo;
pub mod crsj;
pub mod czpr;
pub mod defr;
pub mod defr_eurex;
pub mod defr_xetra;
pub mod dkco;
pub mod dosd;
pub mod dzal;
pub mod egca;
pub mod egca_ndf;
pub mod euta;
pub mod fihe;
pub mod frpa;
pub mod gblo;
pub mod gblo_lme;
pub mod gblo_wmr;
pub mod ghac;
pub mod hkhk;
pub mod hubu;
pub mod idja;
pub mod ilta;
pub mod inmu;
pub mod isre;
pub mod itmi;
pub mod jpto;
pub mod kena;
pub mod krse;
pub mod krse_krx;
pub mod kzal;
pub mod mara;
pub mod mxmc;
pub mod mykl;
pub mod mzma;
pub mod ngla;
pub mod noos;
pub mod nzau;
pub mod nzbd;
pub mod nzwe;
pub mod peli;
pub mod phma;
pub mod plwa;
pub mod plwa_wse;
pub mod robu;
pub mod sari;
pub mod sest;
pub mod sgsi;
pub mod skbr;
pub mod snda;
pub mod thba;
pub mod tris;
pub mod twta;
pub mod uaki;
pub mod ugka;
pub mod usny;
pub mod usny_fed;
pub mod usny_govbond;
pub mod usny_nerc;
pub mod usny_nyse;
pub mod usny_sofr;
pub mod uymo;
pub mod uzta;
pub mod vnha;
pub mod zajo;
pub mod zmlu;
