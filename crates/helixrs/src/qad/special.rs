//! The special functions on a plain float: the error function and the
//! standard normal distribution. Nothing here differentiates; the rules that
//! do are in `elementaries.rs`.
//!
//! The error function is derived from FreeBSD's `s_erf.c`, the fdlibm
//! implementation, whose notice is kept above it. The central and tail fits
//! of the normal quantile are Peter J. Acklam's rational approximation.

use crate::qad::real::Primitive;

/// The error function `erf(x)`.
#[inline]
pub fn erf<T: Primitive>(x: T) -> T {
    x.erf_value()
}

/// The complementary error function `1 − erf(x)`.
#[inline]
pub fn erfc<T: Primitive>(x: T) -> T {
    erfc_impl(x)
}

/// `1 − erf(x)` without the subtraction where it would cost digits.
///
/// Up to 1.25 the complement is at least 0.07 and `1 − erf` keeps all but a
/// few bits. Beyond it the complement is the tail [`erfc_tail`] computes
/// directly, which `erf` itself is built from: subtracting that from one and
/// then from one again would leave `erfc(5)` with four good digits and make
/// everything past six exactly zero.
pub(crate) fn erfc_impl<T: Primitive>(x: T) -> T {
    if x.is_nan() {
        return x;
    }
    let ax = x.abs();
    if ax < T::from(1.25).unwrap() {
        return T::one() - erf_impl(x);
    }
    let two = T::from(2.0).unwrap();
    if x < T::zero() {
        // The tail is below the last bit of two from six on.
        return if ax >= T::from(6.0).unwrap() {
            two
        } else {
            two - erfc_tail(ax)
        };
    }
    // The rational fit runs to 28, where the tail has long since underflowed.
    if ax >= T::from(28.0).unwrap() {
        return T::zero();
    }
    erfc_tail(ax)
}

// The intervals, rational approximations and coefficients of `erf_impl` and
// `erfc_tail` are those of fdlibm's `s_erf.c`:
//
// ====================================================
// Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//
// Developed at SunPro, a Sun Microsystems, Inc. business.
// Permission to use, copy, modify, and distribute this
// software is freely granted, provided that this notice
// is preserved.
// ====================================================

/// `erf(x)`: an odd rational fit below 0.84375, a fit about one up to 1.25,
/// and one less the tail beyond, which is below the last bit from six on.
pub(crate) fn erf_impl<T: Primitive>(x: T) -> T {
    #[inline(always)]
    fn c<T: Primitive>(v: f64) -> T {
        T::from(v).unwrap()
    }
    if x.is_nan() {
        return x;
    }
    let sign = if x < T::zero() { -T::one() } else { T::one() };
    let ax = x.abs();

    if ax < c(0.84375) {
        if ax < c(3.725_290_298_461_914e-9) {
            return c::<T>(0.125) * (c::<T>(8.0) * x + c::<T>(1.027_033_336_764_100_690_53) * x);
        }
        let z = x * x;
        let r = c::<T>(1.283_791_670_955_125_585_61e-1)
            + z * (c::<T>(-3.250_421_072_470_014_993_70e-1)
                + z * (c::<T>(-2.848_174_957_559_851_047_66e-2)
                    + z * (c::<T>(-5.770_270_296_489_441_591_57e-3)
                        + z * c::<T>(-2.376_301_665_665_016_260_84e-5))));
        let s = T::one()
            + z * (c::<T>(3.979_172_239_591_553_528_19e-1)
                + z * (c::<T>(6.502_224_998_876_729_444_85e-2)
                    + z * (c::<T>(5.081_306_281_875_765_627_76e-3)
                        + z * (c::<T>(1.324_947_380_043_216_445_26e-4)
                            + z * c::<T>(-3.960_228_278_775_368_123_20e-6)))));
        return x + x * (r / s);
    }

    if ax < c(1.25) {
        let s = ax - T::one();
        let p = c::<T>(-2.362_118_560_752_659_440_77e-3)
            + s * (c::<T>(4.148_561_186_837_483_316_66e-1)
                + s * (c::<T>(-3.722_078_760_357_013_238_47e-1)
                    + s * (c::<T>(3.183_466_199_011_617_536_74e-1)
                        + s * (c::<T>(-1.108_946_942_823_966_774_76e-1)
                            + s * (c::<T>(3.547_830_432_561_823_593_71e-2)
                                + s * c::<T>(-2.166_375_594_868_790_843_00e-3))))));
        let q = T::one()
            + s * (c::<T>(1.064_208_804_008_442_282_86e-1)
                + s * (c::<T>(5.403_979_177_021_710_489_37e-1)
                    + s * (c::<T>(7.182_865_441_419_626_628_68e-2)
                        + s * (c::<T>(1.261_712_198_087_616_421_12e-1)
                            + s * (c::<T>(1.363_708_391_202_905_073_62e-2)
                                + s * c::<T>(1.198_449_984_679_910_741_70e-2))))));
        let erx: T = c(8.450_629_115_104_675_292_97e-1);
        return sign * (erx + p / q);
    }

    if ax >= c(6.0) {
        return sign;
    }
    sign * (T::one() - erfc_tail(ax))
}

/// `erfc(ax)` for `ax` in `[1.25, 28)`: the tail both `erf` and `erfc` read.
fn erfc_tail<T: Primitive>(ax: T) -> T {
    #[inline(always)]
    fn c<T: Primitive>(v: f64) -> T {
        T::from(v).unwrap()
    }
    let s = T::one() / (ax * ax);
    let (r, q) = if ax < c(1.0 / 0.35) {
        let r = c::<T>(-9.864_944_034_847_148_227_05e-3)
            + s * (c::<T>(-6.938_585_727_071_817_643_72e-1)
                + s * (c::<T>(-1.055_862_622_532_329_098_14e1)
                    + s * (c::<T>(-6.237_533_245_032_600_603_96e1)
                        + s * (c::<T>(-1.623_966_694_625_734_703_55e2)
                            + s * (c::<T>(-1.846_050_929_067_110_359_94e2)
                                + s * (c::<T>(-8.128_743_550_630_659_342_46e1)
                                    + s * c::<T>(-9.814_329_344_169_145_485_92)))))));
        let q = T::one()
            + s * (c::<T>(1.965_127_166_743_925_712_92e1)
                + s * (c::<T>(1.376_577_541_435_190_426_00e2)
                    + s * (c::<T>(4.345_658_774_752_292_288_21e2)
                        + s * (c::<T>(6.453_872_717_332_678_803_36e2)
                            + s * (c::<T>(4.290_081_400_275_678_333_86e2)
                                + s * (c::<T>(1.086_350_055_417_794_351_34e2)
                                    + s * (c::<T>(6.570_249_770_319_281_701_35)
                                        + s * c::<T>(-6.042_441_521_485_809_874_38e-2))))))));
        (r, q)
    } else {
        let r = c::<T>(-9.864_942_924_700_099_285_97e-3)
            + s * (c::<T>(-7.992_832_376_805_230_065_74e-1)
                + s * (c::<T>(-1.775_795_491_775_475_198_89e1)
                    + s * (c::<T>(-1.606_363_848_558_219_160_62e2)
                        + s * (c::<T>(-6.375_664_433_683_896_277_22e2)
                            + s * (c::<T>(-1.025_095_131_611_077_249_54e3)
                                + s * c::<T>(-4.835_191_916_086_513_970_19e2))))));
        let q = T::one()
            + s * (c::<T>(3.033_806_074_348_245_829_24e1)
                + s * (c::<T>(3.257_925_129_965_739_188_26e2)
                    + s * (c::<T>(1.536_729_586_084_436_959_94e3)
                        + s * (c::<T>(3.199_858_219_508_595_539_08e3)
                            + s * (c::<T>(2.553_050_406_433_164_425_83e3)
                                + s * (c::<T>(4.745_285_412_069_553_672_15e2)
                                    + s * c::<T>(-2.244_095_244_658_581_833_62e1)))))));
        (r, q)
    };

    let z: T = c(f64::from_bits(
        ax.to_f64().unwrap().to_bits() & 0xffff_ffff_0000_0000,
    ));
    let tail = (-z * z - c::<T>(0.5625)).exp() * ((z - ax) * (z + ax) + r / q).exp();
    tail / ax
}

/// The standard normal density at `x`.
#[inline]
pub fn normal_density<T: Primitive>(x: T) -> T {
    let inv_sqrt_2pi = T::from(1.0 / (2.0 * std::f64::consts::PI).sqrt()).unwrap();
    inv_sqrt_2pi * (T::from(-0.5).unwrap() * x * x).exp()
}

/// The standard normal distribution function at `x`.
#[inline]
pub fn normal_cdf<T: Primitive>(x: T) -> T {
    let half = T::from(0.5).unwrap();
    let frac_1_sqrt_2 = T::from(std::f64::consts::FRAC_1_SQRT_2).unwrap();
    let z = x * frac_1_sqrt_2;
    // Far enough down, `1 + erf(z)` is a difference of two numbers near one
    // and the probability loses its digits: about a fifth of it by eight
    // standard deviations, all of it by eight and a half. There the lower tail
    // is half the complement, read directly. Above the threshold the sum is
    // exact to the last bit or two and is used as it stands.
    if z <= T::from(-1.25).unwrap() {
        return half * erfc_impl(-z);
    }
    half * (T::one() + erf(z))
}

/// The inverse standard normal distribution function: the `x` whose distribution function is `p`.
#[inline]
pub fn normal_quantile<T: Primitive>(p: T) -> T {
    p.normal_quantile_value()
}

/// The standard normal quantile: Peter J. Acklam's rational approximation
/// (*An algorithm for computing the inverse normal cumulative distribution
/// function*, 2003), a central fit on `[0.02425, 0.97575]` and a tail fit
/// outside it, followed by the one Halley step he recommends for full
/// double precision.
#[inline]
pub(crate) fn inv_norm_cdf_poly<T: Primitive>(p: T) -> T {
    let zero = T::zero();
    let one = T::one();
    let half = T::from(0.5).unwrap();

    // Outside the open interval the quantile is what the limits say it is: the
    // two ends are the infinities and anything else, a NaN included, is not a
    // probability. A caller that must refuse such an input checks before it
    // calls; a kernel that panicked instead took the whole valuation with it.
    if !(p > zero && p < one) {
        return if p == zero {
            T::neg_infinity()
        } else if p == one {
            T::infinity()
        } else {
            T::nan()
        };
    }

    let a1 = T::from(-3.969683028665376e+01).unwrap();
    let a2 = T::from(2.209460984245205e+02).unwrap();
    let a3 = T::from(-2.759285104469687e+02).unwrap();
    let a4 = T::from(1.38357751867269e+02).unwrap();
    let a5 = T::from(-3.066479806614716e+01).unwrap();
    let a6 = T::from(2.506628277459239e+00).unwrap();

    let b1 = T::from(-5.447609879822406e+01).unwrap();
    let b2 = T::from(1.615858368580409e+02).unwrap();
    let b3 = T::from(-1.556989798598866e+02).unwrap();
    let b4 = T::from(6.680131188771972e+01).unwrap();
    let b5 = T::from(-1.328068155288572e+01).unwrap();

    let c1 = T::from(-7.784894002430293e-03).unwrap();
    let c2 = T::from(-3.223964580411365e-01).unwrap();
    let c3 = T::from(-2.400758277161838e+00).unwrap();
    let c4 = T::from(-2.549732539343734e+00).unwrap();
    let c5 = T::from(4.374664141464968e+00).unwrap();
    let c6 = T::from(2.938163982698783e+00).unwrap();

    let d1 = T::from(7.784695709041462e-03).unwrap();
    let d2 = T::from(3.224671290700398e-01).unwrap();
    let d3 = T::from(2.445134137142996e+00).unwrap();
    let d4 = T::from(3.754408661907416e+00).unwrap();

    let p_low = T::from(0.02425).unwrap();
    let p_high = one - p_low;

    let x = if p < p_low {
        let q = (-T::from(2.0).unwrap() * p.ln()).sqrt();
        (((((c1 * q + c2) * q + c3) * q + c4) * q + c5) * q + c6)
            / ((((d1 * q + d2) * q + d3) * q + d4) * q + one)
    } else if p <= p_high {
        let q = p - half;
        let r = q * q;
        (((((a1 * r + a2) * r + a3) * r + a4) * r + a5) * r + a6) * q
            / (((((b1 * r + b2) * r + b3) * r + b4) * r + b5) * r + one)
    } else {
        let q = (-T::from(2.0).unwrap() * (one - p).ln()).sqrt();
        -(((((c1 * q + c2) * q + c3) * q + c4) * q + c5) * q + c6)
            / ((((d1 * q + d2) * q + d3) * q + d4) * q + one)
    };

    // The rational fit is good to about one part in a billion. One Halley
    // step on `Φ(x) − p` takes it to the double's own resolution.
    let e = normal_cdf(x) - p;
    let u = e * T::from((2.0 * std::f64::consts::PI).sqrt()).unwrap() * (half * x * x).exp();
    x - u / (one + half * x * u)
}
