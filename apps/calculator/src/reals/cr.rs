//! Arbitrary-precision Constructive Reals (`CR`), following Hans-J. Boehm's
//! `com.hp.creals.CR` (JLAP 2005, CACM 2017, PLDI 2020).
//!
//! A real number `x` is represented as an immutable DAG node whose `appr(p)`
//! method returns an arbitrary-precision integer `m` satisfying
//! `|m * 2^p - x| < 2^p` (error strictly less than 1 ULP at scale `2^p`).
//! Each node caches its highest-precision evaluation so re-evaluating at
//! coarser precision is O(1) and thread-safe.

use std::sync::{Arc, Mutex, OnceLock};

use num_bigint::BigInt;
use num_traits::{One, Signed, ToPrimitive, Zero};

/// Scale `k` by `2^n`, rounding to the nearest integer (error <= 1/2).
pub fn scale(k: &BigInt, n: i32) -> BigInt {
    if n >= 0 {
        k << (n as usize)
    } else {
        // Add 2^(-n - 1) before arithmetic right shift for round-to-nearest.
        let shift = (-n) as usize;
        let half = BigInt::one() << (shift - 1);
        (k + half) >> shift
    }
}

/// Shift `k` by `n` bits with truncation toward -infinity (floor(k * 2^n)).
fn shift_raw(k: &BigInt, n: i32) -> BigInt {
    if n >= 0 {
        k << (n as usize)
    } else {
        k >> ((-n) as usize)
    }
}

/// Floor of log2(|k|) for nonzero k, or None for 0.
pub fn bigint_msb(k: &BigInt) -> Option<i32> {
    if k.is_zero() {
        None
    } else {
        Some(k.magnitude().bits() as i32 - 1)
    }
}

/// Bound on the bit-length of `n`: `ceil(log2(n))` for `n >= 1`.
fn bound_log2(n: i32) -> i32 {
    if n <= 1 {
        0
    } else {
        (32 - (n - 1).leading_zeros()) as i32
    }
}

struct Cache {
    min_prec: Option<i32>,
    max_appr: BigInt,
}

enum CrOp {
    Int(BigInt),
    Neg(CR),
    Shift(CR, i32),
    Add(CR, CR),
    Mul(CR, CR),
    Inv(CR),
    Sqrt(CR),
    PrescaledExp(CR),
    PrescaledLn(CR),
    PrescaledCos(CR),
    PrescaledSin(CR),
    PrescaledAtan(CR),
    GlPi,
}

struct CrNode {
    op: CrOp,
    cache: Mutex<Cache>,
}

/// A constructive real number, cheap to clone (`Arc`).
#[derive(Clone)]
pub struct CR(Arc<CrNode>);

impl CR {
    fn new(op: CrOp) -> Self {
        Self(Arc::new(CrNode {
            op,
            cache: Mutex::new(Cache {
                min_prec: None,
                max_appr: BigInt::zero(),
            }),
        }))
    }

    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    pub fn from_bigint(n: BigInt) -> Self {
        Self::new(CrOp::Int(n))
    }

    pub fn from_i64(n: i64) -> Self {
        Self::from_bigint(BigInt::from(n))
    }

    pub fn zero() -> Self {
        static ZERO: OnceLock<CR> = OnceLock::new();
        ZERO.get_or_init(|| Self::from_i64(0)).clone()
    }

    pub fn one() -> Self {
        static ONE: OnceLock<CR> = OnceLock::new();
        ONE.get_or_init(|| Self::from_i64(1)).clone()
    }

    /// Gauss-Legendre `pi` (quadratically convergent, cached globally).
    pub fn pi() -> Self {
        static PI: OnceLock<CR> = OnceLock::new();
        PI.get_or_init(|| Self::new(CrOp::GlPi)).clone()
    }

    /// Natural logarithm of 2 (cached globally).
    pub fn ln2() -> Self {
        static LN2: OnceLock<CR> = OnceLock::new();
        LN2.get_or_init(|| {
            // ln(2) = 7*ln(10/9) - 2*ln(25/24) + 3*ln(81/80) — super fast!
            let t1 = Self::prescaled_ln_ratio(1, 9).mul(&Self::from_i64(7));
            let t2 = Self::prescaled_ln_ratio(1, 24).mul(&Self::from_i64(2));
            let t3 = Self::prescaled_ln_ratio(1, 80).mul(&Self::from_i64(3));
            t1.sub(&t2).add(&t3)
        })
        .clone()
    }

    /// Natural logarithm of 10 (cached globally).
    pub fn ln10() -> Self {
        static LN10: OnceLock<CR> = OnceLock::new();
        LN10.get_or_init(|| {
            // ln(10) = 3*ln(2) + ln(10/8) = 3*ln(2) + ln(1 + 1/4)
            Self::ln2()
                .mul(&Self::from_i64(3))
                .add(&Self::prescaled_ln_ratio(1, 4))
        })
        .clone()
    }

    /// Euler's number `e = exp(1)`.
    pub fn e() -> Self {
        static E: OnceLock<CR> = OnceLock::new();
        E.get_or_init(|| Self::one().exp()).clone()
    }

    /// `ln(1 + num/den)` for small `0 < num/den <= 1/4`.
    fn prescaled_ln_ratio(num: i64, den: i64) -> Self {
        let ratio = Self::from_i64(num).div(&Self::from_i64(den));
        Self::new(CrOp::PrescaledLn(ratio))
    }

    /// Returns an integer `m` such that `|m * 2^p - self| < 2^p`.
    pub fn appr(&self, p: i32) -> BigInt {
        {
            let guard = self.0.cache.lock().unwrap();
            if let Some(min_p) = guard.min_prec
                && p >= min_p
            {
                return scale(&guard.max_appr, min_p - p);
            }
        }
        let result = self.compute_appr(p);
        let mut guard = self.0.cache.lock().unwrap();
        if guard.min_prec.is_none_or(|min_p| p < min_p) {
            guard.min_prec = Some(p);
            guard.max_appr = result.clone();
        }
        result
    }

    /// Known most significant bit position from cache, if `|max_appr| > 1`.
    fn known_msd(&self) -> Option<i32> {
        let guard = self.0.cache.lock().unwrap();
        let min_p = guard.min_prec?;
        let abs = guard.max_appr.magnitude();
        if abs.bits() <= 1 {
            None
        } else {
            Some(min_p + abs.bits() as i32 - 1)
        }
    }

    /// Most significant bit position `>= n`, or `None` if `|self| < 2^(n+1)`.
    pub fn msd(&self, n: i32) -> Option<i32> {
        if let Some(k) = self.known_msd() {
            return Some(k);
        }
        let val = self.appr(n - 1);
        if val.magnitude().bits() <= 1 {
            None
        } else {
            Some(n - 1 + val.magnitude().bits() as i32 - 1)
        }
    }

    /// Iteratively search for the most significant bit down to `n`.
    pub fn iter_msd(&self, n: i32) -> Option<i32> {
        let mut prec = 0i32;
        while prec > n + 30 {
            if let Some(m) = self.msd(prec) {
                return Some(m);
            }
            prec = (prec * 3) / 2 - 16;
        }
        self.msd(n)
    }

    /// Find the most significant bit of a known-nonzero number (may diverge if 0!).
    fn msd_nonzero(&self) -> i32 {
        let mut prec = 0i32;
        loop {
            if let Some(m) = self.msd(prec) {
                return m;
            }
            prec = (prec * 3) / 2 - 16;
        }
    }

    /// Approximate comparison within `2^prec`:
    /// Returns `-1` if `self < other`, `1` if `self > other`, `0` if within `2^(prec+1)`.
    pub fn compare_to_abs(&self, other: &Self, prec: i32) -> i8 {
        let p = prec - 1;
        let a = self.appr(p);
        let b = other.appr(p);
        let diff = &a - &b;
        if diff > BigInt::one() {
            1
        } else if diff < -BigInt::one() {
            -1
        } else {
            0
        }
    }

    /// Sign of `self` at precision `2^prec`: `-1`, `0` (indeterminate), or `1`.
    pub fn signum_at(&self, prec: i32) -> i8 {
        let a = self.appr(prec - 1);
        if a > BigInt::one() {
            1
        } else if a < -BigInt::one() {
            -1
        } else {
            0
        }
    }

    /// Exact sign of a known-nonzero constructive real (diverges if zero!).
    pub fn signum_nonzero(&self) -> i8 {
        let mut prec = -20i32;
        loop {
            let s = self.signum_at(prec);
            if s != 0 {
                return s;
            }
            prec = prec.saturating_mul(2);
        }
    }

    /// Exact comparison of two known-unequal constructive reals (diverges if equal!).
    pub fn compare_unequal(&self, other: &Self) -> i8 {
        let mut prec = -20i32;
        loop {
            let c = self.compare_to_abs(other, prec);
            if c != 0 {
                return c;
            }
            prec = prec.saturating_mul(2);
        }
    }

    /// Approximate as `f64`.
    pub fn to_f64(&self) -> f64 {
        let Some(msd) = self.iter_msd(-1080) else {
            return 0.0;
        };
        let prec = msd - 60;
        let appr = self.appr(prec);
        let v = appr.to_f64().unwrap_or(0.0);
        v * (2.0f64).powi(prec)
    }

    /// Returns `m` such that `|m - self * 10^digits| < 1`.
    pub fn scaled_decimal(&self, digits: i32) -> BigInt {
        let ten = BigInt::from(10u32);
        let scaled = if digits >= 0 {
            self.mul(&Self::from_bigint(ten.pow(digits as u32)))
        } else {
            self.div(&Self::from_bigint(ten.pow((-digits) as u32)))
        };
        scaled.appr(0)
    }

    // ------------------------------------------------------------ operations

    pub fn neg(&self) -> Self {
        Self::new(CrOp::Neg(self.clone()))
    }

    pub fn shift(&self, n: i32) -> Self {
        if n == 0 {
            self.clone()
        } else {
            Self::new(CrOp::Shift(self.clone(), n))
        }
    }

    pub fn add(&self, other: &Self) -> Self {
        Self::new(CrOp::Add(self.clone(), other.clone()))
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    pub fn mul(&self, other: &Self) -> Self {
        Self::new(CrOp::Mul(self.clone(), other.clone()))
    }

    pub fn inv(&self) -> Self {
        Self::new(CrOp::Inv(self.clone()))
    }

    pub fn div(&self, other: &Self) -> Self {
        self.mul(&other.inv())
    }

    pub fn sqrt(&self) -> Self {
        Self::new(CrOp::Sqrt(self.clone()))
    }

    /// Exponential `e^x` using `e^x = 2^k * e^(x - k*ln2)` with `|r| <= ln(2)/2 < 0.35`.
    /// This avoids the `e^(-10^100)` performance cliff noted in Boehm PLDI 2020 §7.1.
    pub fn exp(&self) -> Self {
        // Compute rough k = round(x / ln(2)) at precision -10.
        let ln2 = Self::ln2();
        let rough_q = self.div(&ln2).appr(-10);
        // If |k| fits in i32, reduce by k*ln(2) and shift by k.
        let k_shifted = scale(&rough_q, -10);
        if let Some(k) = k_shifted.to_i32() {
            let reduced = if k == 0 {
                self.clone()
            } else {
                self.sub(&ln2.mul(&Self::from_i64(k as i64)))
            };
            // Halve once more so |arg| < 0.25 for fast Taylor convergence.
            let half = reduced.shift(-1);
            let e_half = Self::new(CrOp::PrescaledExp(half));
            let e_red = e_half.mul(&e_half);
            e_red.shift(k)
        } else {
            // Astronomically large positive or negative exponent.
            if k_shifted.is_negative() {
                // Underflow way below any displayable precision — still exact via
                // nested squaring if ever evaluated at insane precision, or
                // fallback to PrescaledExp on halved steps.
                let half = self.shift(-1);
                let eh = half.exp();
                eh.mul(&eh)
            } else {
                let half = self.shift(-1);
                let eh = half.exp();
                eh.mul(&eh)
            }
        }
    }

    /// Natural logarithm `ln(x)` for `x > 0`.
    pub fn ln(&self) -> Self {
        // Reduce x = m * 2^k so that m is in roughly [0.75, 1.5].
        let msd = self.msd_nonzero();
        let shifted = self.shift(-msd); // in [1, 2)
        // Check if shifted > 1.414 (approx > 1448 / 1024).
        let approx = shifted.appr(-10);
        let (norm, k) = if approx > BigInt::from(1448) {
            (shifted.shift(-1), msd + 1)
        } else {
            (shifted, msd)
        };
        // norm is in ~[0.707, 1.415]. Use atanh transform:
        // ln(norm) = 2 * atanh((norm - 1) / (norm + 1)), with |u| < 0.172.
        let num = norm.sub(&Self::one());
        let den = norm.add(&Self::one());
        let u = num.div(&den);
        // ln(norm) = ln(1 + u) - ln(1 - u), or directly 2*(u + u^3/3 + ...).
        let ln_norm = Self::new(CrOp::PrescaledLn(u.clone()))
            .sub(&Self::new(CrOp::PrescaledLn(u.neg())));
        if k == 0 {
            ln_norm
        } else {
            ln_norm.add(&Self::ln2().mul(&Self::from_i64(k as i64)))
        }
    }

    /// Cosine `cos(x)` (x in radians), quadrant-reduced by `pi/2` then halved.
    pub fn cos(&self) -> Self {
        let half_pi = Self::pi().shift(-1);
        let q = self.div(&half_pi).appr(0);
        let q_mod4: BigInt = ((&q % 4i32) + 4i32) % 4i32;
        let q_rem = q_mod4.to_i32().unwrap_or(0);
        let r = if q.is_zero() {
            self.clone()
        } else {
            self.sub(&half_pi.mul(&Self::from_bigint(q)))
        };
        // |r| <= pi/2 < 1.6. Use double-angle if needed or PrescaledCos directly.
        match q_rem {
            0 => Self::cos_small(&r),
            1 => Self::sin_small(&r).neg(),
            2 => Self::cos_small(&r).neg(),
            _ => Self::sin_small(&r),
        }
    }

    /// Sine `sin(x)` (x in radians), quadrant-reduced by `pi/2`.
    pub fn sin(&self) -> Self {
        let half_pi = Self::pi().shift(-1);
        let q = self.div(&half_pi).appr(0);
        let q_mod4: BigInt = ((&q % 4i32) + 4i32) % 4i32;
        let q_rem = q_mod4.to_i32().unwrap_or(0);
        let r = if q.is_zero() {
            self.clone()
        } else {
            self.sub(&half_pi.mul(&Self::from_bigint(q)))
        };
        match q_rem {
            0 => Self::sin_small(&r),
            1 => Self::cos_small(&r),
            2 => Self::sin_small(&r).neg(),
            _ => Self::cos_small(&r).neg(),
        }
    }

    fn cos_small(x: &Self) -> Self {
        // Halve twice: |x/4| < 0.4, cos(2u) = 2*cos^2(u) - 1
        let q = x.shift(-2);
        let c1 = Self::new(CrOp::PrescaledCos(q));
        let c2 = c1.mul(&c1).shift(1).sub(&Self::one());
        c2.mul(&c2).shift(1).sub(&Self::one())
    }

    fn sin_small(x: &Self) -> Self {
        // Halve twice: |x/4| < 0.4, sin(2u) = 2*sin(u)*cos(u)
        let q = x.shift(-2);
        let s1 = Self::new(CrOp::PrescaledSin(q.clone()));
        let c1 = Self::new(CrOp::PrescaledCos(q));
        let s2 = s1.mul(&c1).shift(1);
        let c2 = c1.mul(&c1).shift(1).sub(&Self::one());
        s2.mul(&c2).shift(1)
    }

    pub fn tan(&self) -> Self {
        self.sin().div(&self.cos())
    }

    /// Arctangent `atan(x)` using range reduction `atan(x) = 2*atan(x / (1 + sqrt(1 + x^2)))`
    /// until `|x| < 1/4`, then alternating Taylor series.
    pub fn atan(&self) -> Self {
        // For |x| > 1, use atan(x) = sign(x)*pi/2 - atan(1/x).
        let rough = self.appr(-2); // in units of 1/4
        if rough.magnitude() > BigInt::from(4u32).magnitude() {
            let half_pi = Self::pi().shift(-1);
            let inv_atan = self.inv().atan();
            return if rough.is_negative() {
                half_pi.neg().sub(&inv_atan)
            } else {
                half_pi.sub(&inv_atan)
            };
        }
        // Now |x| <= ~1.25. Apply half-angle formula 3 times so |u| < 0.16.
        let mut u = self.clone();
        for _ in 0..3 {
            let denom = Self::one().add(&Self::one().add(&u.mul(&u)).sqrt());
            u = u.div(&denom);
        }
        Self::new(CrOp::PrescaledAtan(u)).shift(3)
    }

    /// Arcsine `asin(x)` for `|x| <= 1`.
    pub fn asin(&self) -> Self {
        // asin(x) = atan(x / sqrt(1 - x^2))
        let one_minus_sq = Self::one().sub(&self.mul(self));
        self.div(&one_minus_sq.sqrt()).atan()
    }

    /// Arccosine `acos(x)` for `|x| <= 1`.
    pub fn acos(&self) -> Self {
        Self::pi().shift(-1).sub(&self.asin())
    }

    // ------------------------------------------------------------ evaluation

    fn compute_appr(&self, p: i32) -> BigInt {
        match &self.0.op {
            CrOp::Int(n) => scale(n, -p),
            CrOp::Neg(x) => -x.appr(p),
            CrOp::Shift(x, n) => x.appr(p - *n),
            CrOp::Add(x, y) => {
                // Boehm: f_{x+y}(p) = scale(f_x(p-2) + f_y(p-2), -2)
                let a = x.appr(p - 2);
                let b = y.appr(p - 2);
                scale(&(a + b), -2)
            }
            CrOp::Mul(x, y) => compute_mul(x, y, p),
            CrOp::Inv(x) => compute_inv(x, p),
            CrOp::Sqrt(x) => compute_sqrt(x, p),
            CrOp::PrescaledExp(x) => compute_prescaled_exp(x, p),
            CrOp::PrescaledLn(x) => compute_prescaled_ln(x, p),
            CrOp::PrescaledCos(x) => compute_prescaled_cos(x, p),
            CrOp::PrescaledSin(x) => compute_prescaled_sin(x, p),
            CrOp::PrescaledAtan(x) => compute_prescaled_atan(x, p),
            CrOp::GlPi => compute_gl_pi(p),
        }
    }
}

fn compute_mul(x: &CR, y: &CR, p: i32) -> BigInt {
    let half_prec = (p >> 1) - 1;
    let (a, b, msd_a) = match x.msd(half_prec) {
        Some(m) => (x, y, m),
        None => match y.msd(half_prec) {
            Some(m) => (y, x, m),
            None => return BigInt::zero(),
        },
    };
    let prec2 = p - msd_a - 3;
    let appr2 = b.appr(prec2);
    if appr2.is_zero() {
        return BigInt::zero();
    }
    let msd_b = prec2 + appr2.magnitude().bits() as i32 - 1;
    let prec1 = p - msd_b - 3;
    let appr1 = a.appr(prec1);
    let scale_digits = prec1 + prec2 - p;
    scale(&(appr1 * appr2), scale_digits)
}

fn compute_inv(x: &CR, p: i32) -> BigInt {
    let msd = x.msd_nonzero();
    let inv_msd = 1 - msd;
    let digits_needed = inv_msd - p + 3;
    if digits_needed <= 0 {
        return BigInt::zero();
    }
    let prec_needed = msd - digits_needed;
    let log_scale_factor = -p - prec_needed;
    if log_scale_factor < 0 {
        return BigInt::zero();
    }
    let dividend = BigInt::one() << (log_scale_factor as usize);
    let scaled_divisor = x.appr(prec_needed);
    let abs_divisor = scaled_divisor.abs();
    let adj_dividend = dividend + (&abs_divisor >> 1);
    let result: BigInt = adj_dividend / abs_divisor;
    if scaled_divisor.is_negative() {
        -result
    } else {
        result
    }
}

fn compute_sqrt(x: &CR, p: i32) -> BigInt {
    let max_op_prec_needed = 2 * p - 1;
    let max_op_prec_msd = max_op_prec_needed - 2;
    let Some(msd) = x.iter_msd(max_op_prec_msd) else {
        return BigInt::zero();
    };
    let result_msd = msd >> 1;
    let result_digits = result_msd - p;
    if result_digits <= 0 {
        return BigInt::zero();
    }
    // Evaluate x to 2*(p - 2) bits and take integer BigInt::sqrt()!
    // If x_scaled = round(x * 2^(-2*p_in)) with error < 1, then
    // sqrt(x_scaled) has error < 1/(2*sqrt(x_scaled)) < 1/2 at scale 2^(p_in).
    let work_p = p - 2;
    let op_p = 2 * work_p;
    let scaled = x.appr(op_p);
    if scaled <= BigInt::zero() {
        return BigInt::zero();
    }
    let root = scaled.sqrt();
    // root is floor(sqrt(scaled)); check if root+1 is closer to sqrt(scaled).
    let root_p1 = &root + 1u32;
    let best = if &root_p1 * &root_p1 - &scaled < &scaled - &root * &root {
        root_p1
    } else {
        root
    };
    scale(&best, work_p - p)
}

/// `exp(x)` for `|x| <= 0.5`.
fn compute_prescaled_exp(x: &CR, p: i32) -> BigInt {
    if p >= 1 {
        return BigInt::zero();
    }
    let iterations_needed = (-p) / 2 + 2;
    let calc_precision = p - bound_log2(2 * iterations_needed) - 4;
    let op_prec = p - 3;
    let op_appr = x.appr(op_prec);
    let scaled_1 = BigInt::one() << ((-calc_precision) as usize);
    let mut current_term = scaled_1.clone();
    let mut current_sum = scaled_1;
    let mut n = 0i64;
    let max_trunc_error = BigInt::one() << ((p - 4 - calc_precision) as usize);
    while current_term.magnitude() >= max_trunc_error.magnitude() {
        n += 1;
        current_term = scale(&(&current_term * &op_appr), op_prec);
        current_term /= n;
        current_sum += &current_term;
    }
    scale(&current_sum, calc_precision - p)
}

/// `ln(1 + x)` for `|x| <= 0.25`: `x - x^2/2 + x^3/3 - ...`
fn compute_prescaled_ln(x: &CR, p: i32) -> BigInt {
    if p >= 0 {
        return BigInt::zero();
    }
    let iterations_needed = (-p) / 2 + 4;
    let calc_precision = p - bound_log2(2 * iterations_needed) - 4;
    let op_prec = p - 3;
    let op_appr = x.appr(op_prec);
    let mut x_nth = scale(&op_appr, op_prec - calc_precision);
    let mut current_term = x_nth.clone();
    let mut current_sum = current_term.clone();
    let mut n = 1i64;
    let max_trunc_error = BigInt::one() << ((p - 4 - calc_precision) as usize);
    while current_term.magnitude() >= max_trunc_error.magnitude() {
        n += 1;
        x_nth = scale(&(&x_nth * &op_appr), op_prec);
        current_term = &x_nth / n;
        if n % 2 == 0 {
            current_sum -= &current_term;
        } else {
            current_sum += &current_term;
        }
    }
    scale(&current_sum, calc_precision - p)
}

/// `cos(x)` for `|x| <= 0.5`: `1 - x^2/2! + x^4/4! - ...`
fn compute_prescaled_cos(x: &CR, p: i32) -> BigInt {
    if p >= 1 {
        return BigInt::zero();
    }
    let iterations_needed = (-p) / 2 + 4;
    let calc_precision = p - bound_log2(2 * iterations_needed) - 4;
    let op_prec = p - 2;
    let op_appr = x.appr(op_prec);
    let mut current_term = BigInt::one() << ((-calc_precision) as usize);
    let mut current_sum = current_term.clone();
    let mut n = 0i64;
    let max_trunc_error = BigInt::one() << ((p - 4 - calc_precision) as usize);
    while current_term.magnitude() >= max_trunc_error.magnitude() {
        n += 2;
        current_term = scale(&(&current_term * &op_appr), op_prec);
        current_term = scale(&(&current_term * &op_appr), op_prec);
        let divisor = BigInt::from(-n * (n - 1));
        current_term /= divisor;
        current_sum += &current_term;
    }
    scale(&current_sum, calc_precision - p)
}

/// `sin(x)` for `|x| <= 0.5`: `x - x^3/3! + x^5/5! - ...`
fn compute_prescaled_sin(x: &CR, p: i32) -> BigInt {
    if p >= 1 {
        return BigInt::zero();
    }
    let iterations_needed = (-p) / 2 + 4;
    let calc_precision = p - bound_log2(2 * iterations_needed) - 4;
    let op_prec = p - 2;
    let op_appr = x.appr(op_prec);
    let mut current_term = scale(&op_appr, op_prec - calc_precision);
    let mut current_sum = current_term.clone();
    let mut n = 1i64;
    let max_trunc_error = BigInt::one() << ((p - 4 - calc_precision) as usize);
    while current_term.magnitude() >= max_trunc_error.magnitude() {
        n += 2;
        current_term = scale(&(&current_term * &op_appr), op_prec);
        current_term = scale(&(&current_term * &op_appr), op_prec);
        let divisor = BigInt::from(-n * (n - 1));
        current_term /= divisor;
        current_sum += &current_term;
    }
    scale(&current_sum, calc_precision - p)
}

/// `atan(x)` for `|x| <= 0.25`: `x - x^3/3 + x^5/5 - ...`
fn compute_prescaled_atan(x: &CR, p: i32) -> BigInt {
    if p >= 1 {
        return BigInt::zero();
    }
    let iterations_needed = (-p) / 2 + 4;
    let calc_precision = p - bound_log2(2 * iterations_needed) - 4;
    let op_prec = p - 3;
    let op_appr = x.appr(op_prec);
    let mut x_pow = scale(&op_appr, op_prec - calc_precision);
    let mut current_term = x_pow.clone();
    let mut current_sum = current_term.clone();
    let mut n = 1i64;
    let max_trunc_error = BigInt::one() << ((p - 4 - calc_precision) as usize);
    while current_term.magnitude() >= max_trunc_error.magnitude() {
        n += 2;
        x_pow = scale(&(&x_pow * &op_appr), op_prec);
        x_pow = scale(&(&x_pow * &op_appr), op_prec);
        current_term = &x_pow / n;
        if (n / 2) % 2 == 1 {
            current_sum -= &current_term;
        } else {
            current_sum += &current_term;
        }
    }
    scale(&current_sum, calc_precision - p)
}

/// Gauss-Legendre algorithm for `pi` (quadratically convergent).
/// Computes `pi` at fixed-point precision `2^work_p` using `BigInt` arithmetic.
fn compute_gl_pi(p: i32) -> BigInt {
    if p >= 2 {
        return BigInt::zero();
    }
    let bits = (-p) as usize + 32;
    let scale_shift = bits;
    let one = BigInt::one() << scale_shift;
    let mut a = one.clone();
    // b = 1 / sqrt(2) = sqrt(2^(2*bits - 1))
    let mut b = (BigInt::one() << (2 * scale_shift - 1)).sqrt();
    let mut t = BigInt::one() << (scale_shift - 2); // 1/4
    let mut p_pow = BigInt::one();

    // Tolerance: stop when (a - b) < 2^12 (way below our 32 guard bits).
    let tol = BigInt::one() << 12;
    while (&a - &b).abs() > tol {
        let a_next = (&a + &b) >> 1;
        let b_next = (&a * &b).sqrt();
        let diff = &a - &a_next;
        let diff_sq = (&diff * &diff) >> scale_shift;
        t -= &p_pow * &diff_sq;
        a = a_next;
        b = b_next;
        p_pow <<= 1;
    }

    let sum = &a + &b;
    let pi_scaled = (&sum * &sum) / (&t << 2);
    // pi_scaled is pi * 2^scale_shift; shift to 2^(-p).
    let adjust = (-p) - (scale_shift as i32);
    let _ = shift_raw(&BigInt::zero(), 0);
    scale(&pi_scaled, adjust)
}
