//! Unified Real Numbers (`UnifiedReal`), implementing Hans-J. Boehm's PLDI 2020
//! *Towards an API for the Real Numbers* and CACM 2017 *Small-Data Computing:
//! Correct Calculator Arithmetic*.
//!
//! Each `UnifiedReal` represents `rat_factor * cr_factor`, together with an
//! optional symbolic `Property` describing `cr_factor`. This combines:
//! - exact arbitrary-precision arithmetic with `< 1` ULP guaranteed accuracy,
//! - decidable comparisons and exact truncation in common cases via classical
//!   number theory (Niven's theorem, Lindemann-Weierstrass, Lambert's theorem),
//! - scrollable infinite-precision decimal formatting with Boehm's
//!   `…ddddddddddE±k` position-preserving notation.

use std::cmp::Ordering;

use num_bigint::BigInt;
use num_traits::{One, Signed, Zero};

use super::cr::CR;
use super::rational::BoundedRational;

/// Errors returned by domain-checked real operations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RealError {
    DivideByZero,
    Domain,
    Overflow,
}

/// Symbolic property describing `cr_factor` (Boehm PLDI 2020 §6).
///
/// Theorem: A `UnifiedReal` with `prop = Some(p)` is rational iff `p == Property::One`
/// (or `rat_factor == 0`). Every other non-`Irrational` variant's argument is
/// normalized so that `cr_factor` is strictly positive and provably irrational.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Property {
    /// `cr_factor == 1` (the number is exactly `rat_factor`).
    One,
    /// `cr_factor == pi`.
    Pi,
    /// `cr_factor == sqrt(arg)`, where `arg > 0` and `arg` is not a perfect square.
    Sqrt(BoundedRational),
    /// `cr_factor == exp(arg)`, where `arg != 0`.
    Exp(BoundedRational),
    /// `cr_factor == ln(arg)`, where `arg > 1`.
    Ln(BoundedRational),
    /// `cr_factor == log10(arg)`, where `arg > 1` and `arg` is not a power of 10.
    Log10(BoundedRational),
    /// `cr_factor == sin(pi * arg)`, `0 < arg < 1/2`, `arg ∉ {1/6, 1/4, 1/3}`.
    SinPi(BoundedRational),
    /// `cr_factor == tan(pi * arg)`, `0 < arg < 1/2`, `arg ∉ {1/6, 1/4, 1/3}`.
    TanPi(BoundedRational),
    /// `cr_factor == asin(arg)`, `0 < arg < 1`, `arg != 1/2`.
    Asin(BoundedRational),
    /// `cr_factor == atan(arg)`, `arg > 0`, `arg != 1`.
    Atan(BoundedRational),
    /// `cr_factor` is known to be irrational, without a specific closed form.
    Irrational,
}

impl Property {
    fn is_algebraic(&self) -> bool {
        matches!(
            self,
            Self::One | Self::Sqrt(_) | Self::SinPi(_) | Self::TanPi(_)
        )
    }

    fn is_transcendental(&self) -> bool {
        matches!(
            self,
            Self::Pi | Self::Exp(_) | Self::Ln(_) | Self::Log10(_) | Self::Asin(_) | Self::Atan(_)
        )
    }

    /// True if `cr_factor` is guaranteed strictly positive.
    fn is_known_positive(&self) -> bool {
        !matches!(self, Self::Irrational)
    }
}

/// A real number represented as `rat_factor * cr_factor` with optional symbolic `Property`.
#[derive(Clone)]
pub struct UnifiedReal {
    rat_factor: BoundedRational,
    cr_factor: CR,
    prop: Option<Property>,
}

/// A formatted window of a `UnifiedReal` for the calculator display (Boehm CACM 2017).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormattedWindow {
    /// Text to render in the main display.
    pub text: String,
    /// Whether the number has more digits to the right (scrollable).
    pub can_scroll_right: bool,
    /// Whether we are scrolled past the initial position (can scroll back left).
    pub can_scroll_left: bool,
    /// True if the number is an exact finite decimal (no infinite tail).
    pub is_exact_decimal: bool,
    /// Maximum scroll offset for finite decimals, or `None` for infinite expansions.
    pub max_scroll: Option<usize>,
}

impl UnifiedReal {
    fn new(rat_factor: BoundedRational, cr_factor: CR, prop: Option<Property>) -> Self {
        if rat_factor.is_zero() {
            return Self::zero();
        }
        Self {
            rat_factor,
            cr_factor,
            prop,
        }
    }

    pub fn zero() -> Self {
        Self {
            rat_factor: BoundedRational::zero(),
            cr_factor: CR::one(),
            prop: Some(Property::One),
        }
    }

    pub fn one() -> Self {
        Self {
            rat_factor: BoundedRational::one(),
            cr_factor: CR::one(),
            prop: Some(Property::One),
        }
    }

    pub fn from_i64(n: i64) -> Self {
        Self::from_rational(BoundedRational::from_i64(n))
    }

    pub fn from_rational(r: BoundedRational) -> Self {
        if r.is_zero() {
            Self::zero()
        } else {
            Self {
                rat_factor: r,
                cr_factor: CR::one(),
                prop: Some(Property::One),
            }
        }
    }

    pub fn pi() -> Self {
        Self {
            rat_factor: BoundedRational::one(),
            cr_factor: CR::pi(),
            prop: Some(Property::Pi),
        }
    }

    pub fn e() -> Self {
        Self {
            rat_factor: BoundedRational::one(),
            cr_factor: CR::e(),
            prop: Some(Property::Exp(BoundedRational::one())),
        }
    }

    /// Parse a decimal / scientific string (`12.34`, `1e-1000`, etc.) into an exact `UnifiedReal`.
    pub fn from_decimal_str(s: &str) -> Result<Self, RealError> {
        if let Some(r) = BoundedRational::from_decimal_str(s) {
            return Ok(Self::from_rational(r));
        }
        // Fallback for huge exponents (e.g. `1e-10000` or `1e10000`) that exceed
        // BoundedRational's 10,000-bit cap: represent via CR directly!
        let s = s.trim();
        let Some((mantissa, exp_str)) = s.split_once(['e', 'E']) else {
            return Err(RealError::Domain);
        };
        let exp: i64 = exp_str.parse().map_err(|_| RealError::Domain)?;
        if exp.abs() > 1_000_000 {
            return Err(RealError::Overflow);
        }
        let m_rat = BoundedRational::from_decimal_str(mantissa).ok_or(RealError::Domain)?;
        if m_rat.is_zero() {
            return Ok(Self::zero());
        }
        // 10^exp = exp(exp * ln(10)) or pow for moderate exponents.
        let ten_pow = if exp.abs() <= 50_000 {
            let p = BigInt::from(10u32).pow(exp.unsigned_abs() as u32);
            if exp >= 0 {
                CR::from_bigint(p)
            } else {
                CR::from_bigint(p).inv()
            }
        } else {
            CR::ln10().mul(&CR::from_i64(exp)).exp()
        };
        Ok(Self {
            rat_factor: BoundedRational::one(),
            cr_factor: m_rat.to_cr().mul(&ten_pow),
            prop: None,
        })
    }

    pub fn to_cr(&self) -> CR {
        if self.rat_factor.is_zero() {
            CR::zero()
        } else if self.rat_factor.is_one() {
            self.cr_factor.clone()
        } else if self.prop == Some(Property::One) {
            self.rat_factor.to_cr()
        } else {
            self.rat_factor.to_cr().mul(&self.cr_factor)
        }
    }

    pub fn as_rational(&self) -> Option<&BoundedRational> {
        if self.rat_factor.is_zero() || self.prop == Some(Property::One) {
            Some(&self.rat_factor)
        } else {
            None
        }
    }

    // ------------------------------------------------------------ predicates

    pub fn definitely_zero(&self) -> bool {
        self.rat_factor.is_zero()
    }

    pub fn definitely_rational(&self) -> bool {
        self.rat_factor.is_zero() || self.prop == Some(Property::One)
    }

    pub fn definitely_irrational(&self) -> bool {
        !self.rat_factor.is_zero()
            && self.prop.as_ref().is_some_and(|p| *p != Property::One)
    }

    pub fn definitely_algebraic(&self) -> bool {
        self.rat_factor.is_zero()
            || self.prop.as_ref().is_some_and(Property::is_algebraic)
    }

    pub fn definitely_transcendental(&self) -> bool {
        !self.rat_factor.is_zero()
            && self.prop.as_ref().is_some_and(Property::is_transcendental)
    }

    pub fn definitely_nonzero(&self) -> bool {
        if self.rat_factor.is_zero() {
            return false;
        }
        if self.prop.is_some() {
            return true;
        }
        self.to_cr().signum_at(-100) != 0
    }

    /// True if `self` and `other` cannot be rational multiples of each other
    /// (Boehm PLDI 2020 §6.1).
    pub fn definitely_independent(&self, other: &Self) -> bool {
        if self.rat_factor.is_zero() || other.rat_factor.is_zero() {
            return false;
        }
        let (Some(p1), Some(p2)) = (&self.prop, &other.prop) else {
            return false;
        };
        if p1 == p2 {
            return false;
        }
        // Rational vs any irrational property.
        if (*p1 == Property::One) != (*p2 == Property::One) {
            return true;
        }
        // Algebraic vs transcendental (Lindemann-Weierstrass / Niven / Lambert).
        if (p1.is_algebraic() && p2.is_transcendental())
            || (p2.is_algebraic() && p1.is_transcendental())
        {
            return true;
        }
        match (p1, p2) {
            // Lindemann-Weierstrass: e^x and e^y (x != y) are linearly independent over Q.
            (Property::Exp(a), Property::Exp(b)) => a != b,
            // ln(a) and ln(b) are rational multiples iff a^m == b^n.
            (Property::Ln(a), Property::Ln(b)) | (Property::Log10(a), Property::Log10(b)) => {
                !BoundedRational::same_log_base(a, b)
            }
            _ => false,
        }
    }

    fn msb_above(&self, min_bit: i32) -> bool {
        if self.rat_factor.is_zero() {
            return false;
        }
        self.to_cr().iter_msd(min_bit).is_some()
    }

    /// True if `self` and `other` can be safely compared without risking divergence
    /// (Boehm PLDI 2020 Fig. 3).
    pub fn is_comparable(&self, other: &Self) -> bool {
        if self.rat_factor.is_zero() && other.rat_factor.is_zero() {
            return true;
        }
        if let (Some(p1), Some(p2)) = (&self.prop, &other.prop) {
            if p1 == p2 && *p1 != Property::Irrational {
                return true;
            }
            if self.rat_factor == other.rat_factor
                && std::mem::discriminant(p1) == std::mem::discriminant(p2)
                && *p1 != Property::Irrational
            {
                return true;
            }
            if matches!((p1, p2), (Property::Sqrt(_), Property::Sqrt(_))) {
                return true;
            }
            if self.definitely_independent(other)
                && (self.msb_above(-5000) || other.msb_above(-5000))
            {
                return true;
            }
        }
        self.to_cr().compare_to_abs(&other.to_cr(), -100) != 0
    }

    /// Exact comparison (guaranteed to terminate when `is_comparable` is true).
    pub fn exact_compare(&self, other: &Self) -> Ordering {
        if self.rat_factor.is_zero() && other.rat_factor.is_zero() {
            return Ordering::Equal;
        }
        if self.prop.is_some()
            && self.prop == other.prop
            && self.prop != Some(Property::Irrational)
        {
            // All non-Irrational properties have strictly positive cr_factor.
            return self.rat_factor.cmp(&other.rat_factor);
        }
        if self.cr_factor.ptr_eq(&other.cr_factor)
            && self.prop.as_ref().is_some_and(Property::is_known_positive)
        {
            return self.rat_factor.cmp(&other.rat_factor);
        }
        if self.rat_factor == other.rat_factor
            && let (Some(p1), Some(p2)) = (&self.prop, &other.prop)
        {
            let sign = self.rat_factor.signum();
            let inner = match (p1, p2) {
                (Property::Sqrt(a), Property::Sqrt(b))
                | (Property::Exp(a), Property::Exp(b))
                | (Property::Ln(a), Property::Ln(b))
                | (Property::Log10(a), Property::Log10(b))
                | (Property::SinPi(a), Property::SinPi(b))
                | (Property::TanPi(a), Property::TanPi(b))
                | (Property::Asin(a), Property::Asin(b))
                | (Property::Atan(a), Property::Atan(b)) => Some(a.cmp(b)),
                _ => None,
            };
            if let Some(ord) = inner {
                return if sign < 0 { ord.reverse() } else { ord };
            }
        }
        // Two square roots: compare signs, then compare exact rational squares!
        if let (Some(Property::Sqrt(a)), Some(Property::Sqrt(b))) = (&self.prop, &other.prop) {
            let s1 = self.rat_factor.signum();
            let s2 = other.rat_factor.signum();
            if s1 != s2 {
                return s1.cmp(&s2);
            }
            if let (Some(sq1), Some(sq2)) = (
                self.rat_factor
                    .mul(&self.rat_factor)
                    .and_then(|r| r.mul(a)),
                other
                    .rat_factor
                    .mul(&other.rat_factor)
                    .and_then(|r| r.mul(b)),
            ) {
                let ord = sq1.cmp(&sq2);
                return if s1 < 0 { ord.reverse() } else { ord };
            }
        }
        // Fallback: evaluate CRs until they separate.
        match self.to_cr().compare_unequal(&other.to_cr()) {
            -1 => Ordering::Less,
            1 => Ordering::Greater,
            _ => Ordering::Equal,
        }
    }

    /// Exact sign if comparable to zero, else approximate at `-1000` bits.
    pub fn signum_checked(&self) -> Option<i8> {
        if self.rat_factor.is_zero() {
            return Some(0);
        }
        if self.prop.as_ref().is_some_and(Property::is_known_positive) {
            return Some(self.rat_factor.signum());
        }
        let s = self.to_cr().signum_at(-1000);
        if s != 0 { Some(s) } else { None }
    }

    /// Number of decimal places needed for an exact terminating decimal, or `None`.
    pub fn digits_required(&self) -> Option<usize> {
        self.as_rational()?.digits_required()
    }

    /// True if `to_string_truncated` is guaranteed exact (Boehm PLDI 2020 §6.4).
    pub fn exactly_truncatable(&self) -> bool {
        self.definitely_rational() || self.definitely_irrational()
    }

    // ------------------------------------------------------------ arithmetic

    pub fn neg(&self) -> Self {
        Self::new(
            self.rat_factor.neg(),
            self.cr_factor.clone(),
            self.prop.clone(),
        )
    }

    pub fn add(&self, other: &Self) -> Self {
        if self.rat_factor.is_zero() {
            return other.clone();
        }
        if other.rat_factor.is_zero() {
            return self.clone();
        }
        // Same non-Irrational property -> add rational factors!
        if let (Some(p1), Some(p2)) = (&self.prop, &other.prop)
            && p1 == p2
            && *p1 != Property::Irrational
            && let Some(sum) = self.rat_factor.add(&other.rat_factor)
        {
            return Self::new(sum, self.cr_factor.clone(), self.prop.clone());
        }
        // Sum of logs: a*ln(b) + c*ln(d) = ln(b^a * d^c) when a, c are small integers.
        if let (Some(Property::Ln(b)), Some(Property::Ln(d))) = (&self.prop, &other.prop)
            && let (Some(a_i), Some(c_i)) = (self.rat_factor.to_i32(), other.rat_factor.to_i32())
            && a_i.abs() <= 20
            && c_i.abs() <= 20
            && let (Some(ba), Some(dc)) = (b.pow_i32(a_i), d.pow_i32(c_i))
            && let Some(prod) = ba.mul(&dc)
        {
            return Self::from_rational(prod).ln().unwrap_or_else(|_| {
                Self::new(
                    BoundedRational::one(),
                    self.to_cr().add(&other.to_cr()),
                    None,
                )
            });
        }
        // Preserve Irrational tag if independent and neither operand is tiny (< 2^-3500).
        let prop = if self.definitely_independent(other)
            && self.msb_above(-3500)
            && other.msb_above(-3500)
        {
            Some(Property::Irrational)
        } else {
            None
        };
        Self::new(
            BoundedRational::one(),
            self.to_cr().add(&other.to_cr()),
            prop,
        )
    }

    pub fn sub(&self, other: &Self) -> Self {
        self.add(&other.neg())
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.rat_factor.is_zero() || other.rat_factor.is_zero() {
            return Self::zero();
        }
        // Multiplying by a known rational preserves the other's property!
        if self.prop == Some(Property::One)
            && let Some(r) = self.rat_factor.mul(&other.rat_factor)
        {
            return Self::new(r, other.cr_factor.clone(), other.prop.clone());
        }
        if other.prop == Some(Property::One)
            && let Some(r) = self.rat_factor.mul(&other.rat_factor)
        {
            return Self::new(r, self.cr_factor.clone(), self.prop.clone());
        }
        // sqrt(a) * sqrt(b) = sqrt(a * b)  ->  (sqrt(17))^2 == 17!
        if let (Some(Property::Sqrt(a)), Some(Property::Sqrt(b))) = (&self.prop, &other.prop)
            && let (Some(rat_p), Some(rad_p)) =
                (self.rat_factor.mul(&other.rat_factor), a.mul(b))
        {
            let root = Self::sqrt_rational(rad_p);
            return Self::from_rational(rat_p).mul(&root);
        }
        // exp(a) * exp(b) = exp(a + b)
        if let (Some(Property::Exp(a)), Some(Property::Exp(b))) = (&self.prop, &other.prop)
            && let (Some(rat_p), Some(exp_sum)) =
                (self.rat_factor.mul(&other.rat_factor), a.add(b))
        {
            let e = Self::exp_rational(exp_sum);
            return Self::from_rational(rat_p).mul(&e);
        }
        Self::new(
            BoundedRational::one(),
            self.to_cr().mul(&other.to_cr()),
            None,
        )
    }

    pub fn div(&self, other: &Self) -> Result<Self, RealError> {
        if other.definitely_zero() {
            return Err(RealError::DivideByZero);
        }
        if other.signum_checked() == Some(0) {
            return Err(RealError::DivideByZero);
        }
        if self.definitely_zero() {
            return Ok(Self::zero());
        }
        // Same non-Irrational property -> pure rational quotient!
        if let (Some(p1), Some(p2)) = (&self.prop, &other.prop)
            && p1 == p2
            && *p1 != Property::Irrational
            && let Some(q) = self.rat_factor.div(&other.rat_factor)
        {
            return Ok(Self::from_rational(q));
        }
        // Dividing by a rational preserves property.
        if other.prop == Some(Property::One)
            && let Some(q) = self.rat_factor.div(&other.rat_factor)
        {
            return Ok(Self::new(q, self.cr_factor.clone(), self.prop.clone()));
        }
        // Dividing by sqrt(b) -> multiply by sqrt(b)/b.
        if let Some(Property::Sqrt(b)) = &other.prop
            && let Some(den) = other.rat_factor.mul(b)
        {
            let inv_other = Self::new(
                den.inv().ok_or(RealError::Overflow)?,
                other.cr_factor.clone(),
                other.prop.clone(),
            );
            return Ok(self.mul(&inv_other));
        }
        // Dividing by exp(b) -> multiply by exp(-b).
        if let Some(Property::Exp(b)) = &other.prop
            && let Some(inv_r) = other.rat_factor.inv()
        {
            let inv_other = Self::from_rational(inv_r).mul(&Self::exp_rational(b.neg()));
            return Ok(self.mul(&inv_other));
        }
        // y * ln(x) / ln(10) -> y * log10(x)
        if let (Some(Property::Ln(x)), Some(Property::Ln(ten))) = (&self.prop, &other.prop)
            && *ten == BoundedRational::from_i64(10)
            && let Some(q) = self.rat_factor.div(&other.rat_factor)
        {
            return Ok(Self::from_rational(q).mul(&Self::log10_rational(x.clone())));
        }
        // Check that divisor isn't zero within reasonable precision before inverting.
        if !other.definitely_nonzero() {
            return Err(RealError::DivideByZero);
        }
        Ok(Self::new(
            BoundedRational::one(),
            self.to_cr().div(&other.to_cr()),
            None,
        ))
    }

    pub fn sqrt(&self) -> Result<Self, RealError> {
        if self.definitely_zero() {
            return Ok(Self::zero());
        }
        if let Some(s) = self.signum_checked()
            && s < 0
        {
            return Err(RealError::Domain);
        }
        if let Some(r) = self.as_rational() {
            return Ok(Self::sqrt_rational(r.clone()));
        }
        // sqrt(r * exp(a)) = sqrt(r) * exp(a/2)
        if let Some(Property::Exp(a)) = &self.prop
            && self.rat_factor.is_positive()
            && let Some(half_a) = a.mul(&BoundedRational::half())
        {
            let sr = Self::sqrt_rational(self.rat_factor.clone());
            return Ok(sr.mul(&Self::exp_rational(half_a)));
        }
        Ok(Self::new(
            BoundedRational::one(),
            self.to_cr().sqrt(),
            None,
        ))
    }

    fn sqrt_rational(r: BoundedRational) -> Self {
        if r.is_zero() {
            return Self::zero();
        }
        if let Some(exact) = r.exact_sqrt() {
            return Self::from_rational(exact);
        }
        Self {
            rat_factor: BoundedRational::one(),
            cr_factor: r.to_cr().sqrt(),
            prop: Some(Property::Sqrt(r)),
        }
    }

    pub fn exp(&self) -> Self {
        if self.definitely_zero() {
            return Self::one();
        }
        if let Some(r) = self.as_rational() {
            return Self::exp_rational(r.clone());
        }
        // exp(k * ln(b)) = b^k for integer k!
        if let Some(Property::Ln(b)) = &self.prop
            && let Some(k) = self.rat_factor.to_i32()
            && let Some(pow) = b.pow_i32(k)
        {
            return Self::from_rational(pow);
        }
        Self::new(BoundedRational::one(), self.to_cr().exp(), None)
    }

    fn exp_rational(r: BoundedRational) -> Self {
        if r.is_zero() {
            return Self::one();
        }
        let cr = r.to_cr().exp();
        Self {
            rat_factor: BoundedRational::one(),
            cr_factor: cr,
            prop: Some(Property::Exp(r)),
        }
    }

    pub fn ln(&self) -> Result<Self, RealError> {
        if self.definitely_zero() {
            return Err(RealError::Domain);
        }
        if let Some(s) = self.signum_checked()
            && s <= 0
        {
            return Err(RealError::Domain);
        }
        if let Some(r) = self.as_rational() {
            if r.is_one() {
                return Ok(Self::zero());
            }
            if r > &BoundedRational::one() {
                return Ok(Self {
                    rat_factor: BoundedRational::one(),
                    cr_factor: r.to_cr().ln(),
                    prop: Some(Property::Ln(r.clone())),
                });
            }
            if let Some(inv) = r.inv() {
                return Ok(Self {
                    rat_factor: BoundedRational::from_i64(-1),
                    cr_factor: inv.to_cr().ln(),
                    prop: Some(Property::Ln(inv)),
                });
            }
        }
        // ln(e^a) = a  (Boehm PLDI 2020 §7.2: ln(e^2) == 2!)
        if let Some(Property::Exp(a)) = &self.prop
            && self.rat_factor.is_one()
        {
            return Ok(Self::from_rational(a.clone()));
        }
        Ok(Self::new(
            BoundedRational::one(),
            self.to_cr().ln(),
            None,
        ))
    }

    pub fn log10(&self) -> Result<Self, RealError> {
        if self.definitely_zero() {
            return Err(RealError::Domain);
        }
        if let Some(s) = self.signum_checked()
            && s <= 0
        {
            return Err(RealError::Domain);
        }
        if let Some(r) = self.as_rational() {
            return Ok(Self::log10_rational(r.clone()));
        }
        let ln_x = self.ln()?;
        ln_x.div(&Self::from_i64(10).ln()?)
    }

    fn log10_rational(r: BoundedRational) -> Self {
        if let Some(k) = r.exact_log10() {
            return Self::from_i64(k as i64);
        }
        if r > BoundedRational::one() {
            let cr = r.to_cr().ln().div(&CR::ln10());
            Self {
                rat_factor: BoundedRational::one(),
                cr_factor: cr,
                prop: Some(Property::Log10(r)),
            }
        } else if let Some(inv) = r.inv() {
            let cr = inv.to_cr().ln().div(&CR::ln10());
            Self {
                rat_factor: BoundedRational::from_i64(-1),
                cr_factor: cr,
                prop: Some(Property::Log10(inv)),
            }
        } else {
            Self::new(
                BoundedRational::one(),
                r.to_cr().ln().div(&CR::ln10()),
                None,
            )
        }
    }

    /// `sin(x)` with `x` in radians (Boehm PLDI 2020 Fig. 2).
    pub fn sin(&self) -> Self {
        if self.definitely_zero() {
            return Self::zero();
        }
        // sin(asin(y)) = y
        if let Some(Property::Asin(y)) = &self.prop
            && self.rat_factor.is_one()
        {
            return Self::from_rational(y.clone());
        }
        if self.prop == Some(Property::Pi) {
            return Self::sin_pi_rational(self.rat_factor.clone());
        }
        let prop = if self.definitely_algebraic() {
            Some(Property::Irrational)
        } else {
            None
        };
        Self::new(BoundedRational::one(), self.to_cr().sin(), prop)
    }

    /// `cos(x) = sin(x + pi/2)` (Boehm PLDI 2020 Fig. 2).
    pub fn cos(&self) -> Self {
        if self.definitely_zero() {
            return Self::one();
        }
        let shifted = self.add(&Self::from_rational(BoundedRational::half()).mul(&Self::pi()));
        let res = shifted.sin();
        if res.prop.is_none() && self.definitely_algebraic() {
            Self::new(res.rat_factor, res.cr_factor, Some(Property::Irrational))
        } else {
            res
        }
    }

    /// `tan(x)` with `x` in radians.
    pub fn tan(&self) -> Result<Self, RealError> {
        if self.definitely_zero() {
            return Ok(Self::zero());
        }
        // tan(atan(y)) = y  (Boehm CACM 2017: tan(atan(10^20)) == 10^20!)
        if let Some(Property::Atan(y)) = &self.prop
            && self.rat_factor.is_one()
        {
            return Ok(Self::from_rational(y.clone()));
        }
        if self.prop == Some(Property::Pi) {
            return Self::tan_pi_rational(self.rat_factor.clone());
        }
        let s = self.sin();
        let c = self.cos();
        let res = s.div(&c)?;
        if res.prop.is_none() && self.definitely_algebraic() {
            Ok(Self::new(
                res.rat_factor,
                res.cr_factor,
                Some(Property::Irrational),
            ))
        } else {
            Ok(res)
        }
    }

    /// Exact `sin(pi * q)` with argument reduction to `(0, 1/2)` and special angles.
    fn sin_pi_rational(q: BoundedRational) -> Self {
        // Reduce q mod 2 into [0, 2).
        let two = BoundedRational::from_i64(2);
        let k = q.div(&two).map(|x| x.floor_bigint()).unwrap_or_default();
        let r = q
            .sub(&BoundedRational::from_bigint(k * 2))
            .unwrap_or(q);
        // Now r in [0, 2). If r >= 1, sin(pi*r) = -sin(pi*(r-1)).
        let (neg, r) = if r >= BoundedRational::one() {
            (true, r.sub(&BoundedRational::one()).unwrap())
        } else {
            (false, r)
        };
        // Now r in [0, 1). If r > 1/2, sin(pi*r) = sin(pi*(1-r)).
        let half = BoundedRational::half();
        let r = if r > half {
            BoundedRational::one().sub(&r).unwrap()
        } else {
            r
        };
        // Now r in [0, 1/2]. Check special angles: 0, 1/6, 1/4, 1/3, 1/2.
        let val = if r.is_zero() {
            Self::zero()
        } else if r == half {
            Self::one()
        } else if r == BoundedRational::new(BigInt::from(1), BigInt::from(6)).unwrap() {
            Self::from_rational(half)
        } else if r == BoundedRational::new(BigInt::from(1), BigInt::from(4)).unwrap() {
            Self::sqrt_rational(half)
        } else if r == BoundedRational::new(BigInt::from(1), BigInt::from(3)).unwrap() {
            Self::sqrt_rational(BoundedRational::new(BigInt::from(3), BigInt::from(4)).unwrap())
        } else {
            let cr = r.to_cr().mul(&CR::pi()).sin();
            Self {
                rat_factor: BoundedRational::one(),
                cr_factor: cr,
                prop: Some(Property::SinPi(r)),
            }
        };
        if neg { val.neg() } else { val }
    }

    /// Exact `tan(pi * q)` with argument reduction to `(0, 1/2)` and pole check at `1/2`.
    fn tan_pi_rational(q: BoundedRational) -> Result<Self, RealError> {
        let k = q.floor_bigint();
        let r = q.sub(&BoundedRational::from_bigint(k)).unwrap_or(q);
        // r in [0, 1).
        let half = BoundedRational::half();
        if r == half {
            return Err(RealError::Domain);
        }
        let (neg, r) = if r > half {
            (true, BoundedRational::one().sub(&r).unwrap())
        } else {
            (false, r)
        };
        // r in [0, 1/2). Special angles: 0, 1/6, 1/4, 1/3.
        let val = if r.is_zero() {
            Self::zero()
        } else if r == BoundedRational::new(BigInt::from(1), BigInt::from(4)).unwrap() {
            Self::one()
        } else if r == BoundedRational::new(BigInt::from(1), BigInt::from(6)).unwrap() {
            Self::sqrt_rational(BoundedRational::new(BigInt::from(1), BigInt::from(3)).unwrap())
        } else if r == BoundedRational::new(BigInt::from(1), BigInt::from(3)).unwrap() {
            Self::sqrt_rational(BoundedRational::from_i64(3))
        } else {
            let cr = r.to_cr().mul(&CR::pi()).tan();
            Self {
                rat_factor: BoundedRational::one(),
                cr_factor: cr,
                prop: Some(Property::TanPi(r)),
            }
        };
        Ok(if neg { val.neg() } else { val })
    }

    pub fn asin(&self) -> Result<Self, RealError> {
        let one = Self::one();
        let neg_one = one.neg();
        if self.is_comparable(&one) && self.exact_compare(&one) == Ordering::Greater {
            return Err(RealError::Domain);
        }
        if self.is_comparable(&neg_one) && self.exact_compare(&neg_one) == Ordering::Less {
            return Err(RealError::Domain);
        }
        if self.definitely_zero() {
            return Ok(Self::zero());
        }
        if let Some(Property::SinPi(q)) = &self.prop {
            if self.rat_factor.is_one() {
                return Ok(Self::from_rational(q.clone()).mul(&Self::pi()));
            }
            if self.rat_factor == BoundedRational::from_i64(-1) {
                return Ok(Self::from_rational(q.neg()).mul(&Self::pi()));
            }
        }
        if let Some(r) = self.as_rational() {
            let neg = r.is_negative();
            let abs_r = r.abs();
            let val = if abs_r.is_one() {
                Self::from_rational(BoundedRational::half()).mul(&Self::pi())
            } else if abs_r == BoundedRational::half() {
                Self::from_rational(BoundedRational::new(BigInt::from(1), BigInt::from(6)).unwrap())
                    .mul(&Self::pi())
            } else {
                Self {
                    rat_factor: BoundedRational::one(),
                    cr_factor: abs_r.to_cr().asin(),
                    prop: Some(Property::Asin(abs_r)),
                }
            };
            return Ok(if neg { val.neg() } else { val });
        }
        Ok(Self::new(
            BoundedRational::one(),
            self.to_cr().asin(),
            None,
        ))
    }

    pub fn acos(&self) -> Result<Self, RealError> {
        let half_pi = Self::from_rational(BoundedRational::half()).mul(&Self::pi());
        Ok(half_pi.sub(&self.asin()?))
    }

    pub fn atan(&self) -> Self {
        if self.definitely_zero() {
            return Self::zero();
        }
        if let Some(Property::TanPi(q)) = &self.prop {
            if self.rat_factor.is_one() {
                return Self::from_rational(q.clone()).mul(&Self::pi());
            }
            if self.rat_factor == BoundedRational::from_i64(-1) {
                return Self::from_rational(q.neg()).mul(&Self::pi());
            }
        }
        if let Some(r) = self.as_rational() {
            let neg = r.is_negative();
            let abs_r = r.abs();
            let val = if abs_r.is_one() {
                Self::from_rational(
                    BoundedRational::new(BigInt::from(1), BigInt::from(4)).unwrap(),
                )
                .mul(&Self::pi())
            } else {
                Self {
                    rat_factor: BoundedRational::one(),
                    cr_factor: abs_r.to_cr().atan(),
                    prop: Some(Property::Atan(abs_r)),
                }
            };
            return if neg { val.neg() } else { val };
        }
        Self::new(BoundedRational::one(), self.to_cr().atan(), None)
    }

    /// Exponentiation `self ^ exp`.
    pub fn pow(&self, exp: &Self) -> Result<Self, RealError> {
        if exp.definitely_zero() {
            return Ok(Self::one());
        }
        if self.definitely_zero() {
            if let Some(s) = exp.signum_checked()
                && s <= 0
            {
                return Err(RealError::Domain);
            }
            return Ok(Self::zero());
        }
        // Integer exponent: use exact exponentiation by squaring (handles negative bases too!).
        if let Some(e_rat) = exp.as_rational() {
            if let Some(n) = e_rat.to_i32()
                && n.abs() <= 100_000
            {
                return self.pow_i32(n);
            }
            // Half-integer power `x^(1/2) = sqrt(x)`
            if *e_rat == BoundedRational::half() {
                return self.sqrt();
            }
        }
        // e ^ x
        if let Some(Property::Exp(one)) = &self.prop
            && self.rat_factor.is_one()
            && one.is_one()
        {
            return Ok(exp.exp());
        }
        if let Some(s) = self.signum_checked()
            && s < 0
        {
            return Err(RealError::Domain);
        }
        let ln_base = self.ln()?;
        Ok(ln_base.mul(exp).exp())
    }

    fn pow_i32(&self, n: i32) -> Result<Self, RealError> {
        if n == 0 {
            return Ok(Self::one());
        }
        if n < 0 {
            return Self::one().div(&self.pow_i32(n.checked_neg().ok_or(RealError::Overflow)?)?);
        }
        let mut result = Self::one();
        let mut base = self.clone();
        let mut e = n as u32;
        while e > 0 {
            if e & 1 == 1 {
                result = result.mul(&base);
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base);
            }
        }
        Ok(result)
    }

    /// Convert degrees to radians (`x * pi / 180`), keeping `Property::Pi` exact!
    pub fn deg_to_rad(&self) -> Self {
        let factor = BoundedRational::new(BigInt::from(1), BigInt::from(180)).unwrap();
        self.mul(&Self::from_rational(factor).mul(&Self::pi()))
    }

    /// Convert radians to degrees (`x * 180 / pi`).
    pub fn rad_to_deg(&self) -> Self {
        let deg_per_rad = Self::from_i64(180).div(&Self::pi()).unwrap();
        self.mul(&deg_per_rad)
    }

    // ------------------------------------------------------------ formatting

    /// Exact truncated decimal string with `n` digits after the decimal point
    /// (Boehm PLDI 2020 §6.4: exact truncation toward zero when `exactly_truncatable()`).
    pub fn to_string_truncated(&self, n: usize) -> String {
        if let Some(r) = self.as_rational() {
            return r.to_truncated_decimal(n);
        }
        let cr = self.to_cr();
        let mut scaled = cr.scaled_decimal(n as i32);
        // When exactly_truncatable(), compare scaled/10^n against self so we
        // strictly truncate toward zero (never display 17.0000 when true is 16.9999...).
        if self.exactly_truncatable() {
            let ten_pow = BigInt::from(10u32).pow(n as u32);
            if let Some(cand_rat) = BoundedRational::new(scaled.clone(), ten_pow) {
                let cand = Self::from_rational(cand_rat);
                if self.is_comparable(&cand) {
                    let ord = self.exact_compare(&cand);
                    if !scaled.is_negative() && ord == Ordering::Less {
                        scaled -= 1;
                    } else if scaled.is_negative() && ord == Ordering::Greater {
                        scaled += 1;
                    }
                }
            }
        }
        format_scaled_decimal(&scaled, n)
    }

    /// Approximate base-10 exponent `floor(log10(|self|))`, or `None` if zero / `< 10^-320`.
    fn approx_log10(&self) -> Option<i32> {
        if self.definitely_zero() {
            return None;
        }
        let msd = self.to_cr().iter_msd(-1080)?;
        // log10(2) ≈ 0.3010299956639812
        let est = ((msd as f64) * 0.3010299956639812).floor() as i32;
        // Refine by checking scaled_decimal(-est): should be in [1, 10).
        let check = self.to_cr().scaled_decimal(-est).abs();
        if check >= BigInt::from(10u32) {
            Some(est + 1)
        } else if check.is_zero() {
            Some(est - 1)
        } else {
            Some(est)
        }
    }

    /// Format a display window of at most `max_chars` characters at horizontal
    /// digit scroll offset `scroll_offset` (Boehm CACM 2017 "Scrollable Results").
    pub fn format_window(&self, max_chars: usize, scroll_offset: usize) -> FormattedWindow {
        let max_chars = max_chars.max(8);
        if self.definitely_zero() {
            return FormattedWindow {
                text: "0".to_owned(),
                can_scroll_right: false,
                can_scroll_left: false,
                is_exact_decimal: true,
                max_scroll: Some(0),
            };
        }

        // Case 1: Exact finite decimal!
        if let Some(r) = self.as_rational()
            && let Some(exact) = r.to_exact_decimal()
        {
            let total_len = exact.chars().count();
            if total_len <= max_chars {
                return FormattedWindow {
                    text: exact,
                    can_scroll_right: false,
                    can_scroll_left: false,
                    is_exact_decimal: true,
                    max_scroll: Some(0),
                };
            }
            // Long exact finite decimal (e.g., 2^100 or 1/2^40):
            // If scroll_offset == 0 and it's huge/tiny, show scientific notation first,
            // or allow scrolling cleanly up to the exact final digit.
            let max_off = total_len.saturating_sub(max_chars - 1);
            let off = scroll_offset.min(max_off);
            let slice: String = if off == 0 {
                let take = max_chars - 1;
                let s: String = exact.chars().take(take).collect();
                format!("{s}…")
            } else {
                let avail = max_chars - 1;
                let s: String = exact.chars().skip(off).take(avail).collect();
                format!("…{s}")
            };
            return FormattedWindow {
                text: slice,
                can_scroll_right: off < max_off,
                can_scroll_left: off > 0,
                is_exact_decimal: true,
                max_scroll: Some(max_off),
            };
        }

        // Case 2: Non-terminating decimal (repeating rational or irrational)!
        let Some(exp10) = self.approx_log10() else {
            // Indistinguishable from 0 down to 10^-320 (CACM 2017 footnote n).
            let zeros = "0".repeat(max_chars.saturating_sub(2).min(10));
            return FormattedWindow {
                text: format!("0.{zeros}"),
                can_scroll_right: true,
                can_scroll_left: scroll_offset > 0,
                is_exact_decimal: false,
                max_scroll: None,
            };
        };

        let neg = self.signum_checked().unwrap_or(1) < 0;
        let sign_len = usize::from(neg);

        // Decide whether initial view uses normal decimal or scientific notation.
        let use_sci_initial = exp10 >= (max_chars as i32 - sign_len as i32 - 1) || exp10 <= -5;

        if !use_sci_initial {
            // Normal decimal view when scroll_offset == 0, e.g. `3.1415926535`.
            let int_digits = if exp10 >= 0 { (exp10 + 1) as usize } else { 1 };
            let prefix_len = sign_len + int_digits + 1; // sign + int + '.'
            let visible_frac = max_chars.saturating_sub(prefix_len);
            if scroll_offset == 0 {
                let full = self.to_string_truncated(visible_frac);
                return FormattedWindow {
                    text: full,
                    can_scroll_right: true,
                    can_scroll_left: false,
                    is_exact_decimal: false,
                    max_scroll: None,
                };
            }
            // Scrolled right! Once decimal point scrolls off left, use Boehm's
            // `…ddddddddE±k` trailing-exponent notation so the user always knows
            // the exact place value of the rightmost digit!
            let total_frac = visible_frac + scroll_offset;
            let full = self.to_string_truncated(total_frac);
            let dot_pos = full.find('.').unwrap_or(full.len());
            if scroll_offset <= dot_pos {
                // Decimal point is still visible if we keep it, or just past it.
                let chars: Vec<char> = full.chars().collect();
                let start = scroll_offset;
                let window: String = chars
                    .iter()
                    .skip(start)
                    .take(max_chars - 1)
                    .collect();
                return FormattedWindow {
                    text: format!("…{window}"),
                    can_scroll_right: true,
                    can_scroll_left: true,
                    is_exact_decimal: false,
                    max_scroll: None,
                };
            }
            // Decimal point scrolled off: Boehm's `…ddddddddE-k` format!
            let right_exp = -(total_frac as i32);
            let exp_tag = format!("E{right_exp}");
            let digit_slots = max_chars.saturating_sub(1 + exp_tag.len()).max(4);
            let digits_only: String = full.chars().filter(|c| c.is_ascii_digit()).collect();
            let tail: String = digits_only
                .chars()
                .rev()
                .take(digit_slots)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            return FormattedWindow {
                text: format!("…{tail}{exp_tag}"),
                can_scroll_right: true,
                can_scroll_left: true,
                is_exact_decimal: false,
                max_scroll: None,
            };
        }

        // Scientific notation view (very large or very small numbers).
        if scroll_offset == 0 {
            let exp_tag = format!("E{exp10}");
            // Reserve sign + leading digit + '.' + exp_tag
            let frac_slots = max_chars
                .saturating_sub(sign_len + 2 + exp_tag.len())
                .max(3);
            let digits = self.scaled_digits_truncated(exp10, frac_slots + 1);
            let first = &digits[..1];
            let rest = &digits[1..];
            let sign = if neg { "-" } else { "" };
            FormattedWindow {
                text: format!("{sign}{first}.{rest}{exp_tag}"),
                can_scroll_right: true,
                can_scroll_left: false,
                is_exact_decimal: false,
                max_scroll: None,
            }
        } else {
            // Boehm CACM 2017 scrolled scientific notation: `…33333333333E7`
            // Rightmost displayed digit is at 10^right_exp.
            let initial_mantissa = max_chars.saturating_sub(sign_len + 5).max(5);
            let total_sig = initial_mantissa + scroll_offset;
            let right_exp = exp10 - (total_sig as i32) + 1;
            let exp_tag = format!("E{right_exp}");
            let digit_slots = max_chars.saturating_sub(1 + exp_tag.len()).max(4);
            let digits = self.scaled_digits_truncated(exp10, total_sig);
            let tail: String = digits
                .chars()
                .rev()
                .take(digit_slots)
                .collect::<String>()
                .chars()
                .rev()
                .collect();
            FormattedWindow {
                text: format!("…{tail}{exp_tag}"),
                can_scroll_right: true,
                can_scroll_left: true,
                is_exact_decimal: false,
                max_scroll: None,
            }
        }
    }

    /// Return `count` significant digits of `|self|` starting at `10^exp10`, truncated toward 0.
    fn scaled_digits_truncated(&self, exp10: i32, count: usize) -> String {
        let shift = (count as i32) - 1 - exp10;
        let cr = self.to_cr();
        let mut scaled = cr.scaled_decimal(shift).abs();
        // Exact truncation check when safe.
        if self.exactly_truncatable() {
            let abs_self = if self.signum_checked().unwrap_or(1) < 0 {
                self.neg()
            } else {
                self.clone()
            };
            let cand_rat = if shift >= 0 {
                BoundedRational::new(scaled.clone(), BigInt::from(10u32).pow(shift as u32))
            } else {
                BoundedRational::new(
                    &scaled * BigInt::from(10u32).pow((-shift) as u32),
                    BigInt::one(),
                )
            };
            if let Some(cr_rat) = cand_rat {
                let cand = Self::from_rational(cr_rat);
                if abs_self.is_comparable(&cand)
                    && abs_self.exact_compare(&cand) == Ordering::Less
                    && !scaled.is_zero()
                {
                    scaled -= 1;
                }
            }
        }
        let mut s = scaled.to_string();
        while s.len() < count {
            s.insert(0, '0');
        }
        if s.len() > count {
            s.truncate(count);
        }
        s
    }

    /// Optional compact symbolic label (e.g., `1/3`, `√2`, `π/2`, `e²`) for display chip.
    pub fn exact_symbolic_label(&self) -> Option<String> {
        if self.rat_factor.is_zero() {
            return None;
        }
        let prop = self.prop.as_ref()?;
        let r = &self.rat_factor;
        // Skip overly huge fractions in the chip.
        if r.num().magnitude().bits() > 40 || r.den().magnitude().bits() > 40 {
            return None;
        }
        match prop {
            Property::One => {
                // Only show fraction chip if non-terminating rational (like 1/3, 22/7).
                if r.digits_required().is_none() {
                    Some(format!("{r}"))
                } else {
                    None
                }
            }
            Property::Pi => Some(format_rat_times_sym(r, "π")),
            Property::Sqrt(arg) => {
                if arg.num().magnitude().bits() > 32 || arg.den().magnitude().bits() > 32 {
                    return None;
                }
                let sym = if arg.is_integer() {
                    format!("√{}", arg.num())
                } else {
                    format!("√({arg})")
                };
                Some(format_rat_times_sym(r, &sym))
            }
            Property::Exp(arg) => {
                if arg.num().magnitude().bits() > 16 || arg.den().magnitude().bits() > 16 {
                    return None;
                }
                let sym = if arg.is_one() {
                    "e".to_owned()
                } else {
                    format!("e^({arg})")
                };
                Some(format_rat_times_sym(r, &sym))
            }
            Property::Ln(arg) => {
                if arg.num().magnitude().bits() > 24 || arg.den().magnitude().bits() > 24 {
                    return None;
                }
                Some(format_rat_times_sym(r, &format!("ln({arg})")))
            }
            Property::Log10(arg) => {
                if arg.num().magnitude().bits() > 24 || arg.den().magnitude().bits() > 24 {
                    return None;
                }
                Some(format_rat_times_sym(r, &format!("log({arg})")))
            }
            _ => None,
        }
    }
}

fn format_rat_times_sym(r: &BoundedRational, sym: &str) -> String {
    let neg = r.is_negative();
    let sign = if neg { "−" } else { "" };
    let abs_num = r.num().abs();
    let den = r.den();
    if den.is_one() {
        if abs_num.is_one() {
            format!("{sign}{sym}")
        } else {
            format!("{sign}{abs_num}{sym}")
        }
    } else if abs_num.is_one() {
        format!("{sign}{sym}/{den}")
    } else {
        format!("{sign}{abs_num}{sym}/{den}")
    }
}

fn format_scaled_decimal(scaled: &BigInt, n: usize) -> String {
    if scaled.is_zero() {
        return if n == 0 {
            "0".to_owned()
        } else {
            format!("0.{}", "0".repeat(n))
        };
    }
    let neg = scaled.is_negative();
    let s = scaled.abs().to_string();
    let body = if n == 0 {
        s
    } else if s.len() <= n {
        let zeros = "0".repeat(n - s.len());
        format!("0.{zeros}{s}")
    } else {
        let split = s.len() - n;
        format!("{}.{}", &s[..split], &s[split..])
    };
    if neg { format!("-{body}") } else { body }
}
