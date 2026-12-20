//! Bounded arbitrary-precision rational numbers (`BoundedRational`), following
//! Hans-J. Boehm (PLDI 2020 §6).
//!
//! Rationals are kept reduced (`den > 0`, `gcd(|num|, den) == 1`). Whenever an
//! operation would exceed `MAX_SIZE_BITS` (10,000 bits total for numerator and
//! denominator when `den > 1`), it returns `None` so `UnifiedReal` falls back
//! to constructive real arithmetic without exponential size blowup.

use std::cmp::Ordering;
use std::fmt;

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, ToPrimitive, Zero};

use super::cr::CR;

/// Maximum combined bit-length of numerator + denominator (when `den > 1`).
pub const MAX_SIZE_BITS: u64 = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BoundedRational {
    num: BigInt,
    den: BigInt,
}

impl BoundedRational {
    /// Construct a reduced `BoundedRational`, returning `None` if `den == 0`
    /// or the reduced form exceeds `MAX_SIZE_BITS`.
    pub fn new(mut num: BigInt, mut den: BigInt) -> Option<Self> {
        if den.is_zero() {
            return None;
        }
        if num.is_zero() {
            return Some(Self {
                num: BigInt::zero(),
                den: BigInt::one(),
            });
        }
        if den.is_negative() {
            num = -num;
            den = -den;
        }
        let g = num.gcd(&den);
        if !g.is_one() {
            num /= &g;
            den /= &g;
        }
        if !den.is_one() && num.magnitude().bits() + den.magnitude().bits() > MAX_SIZE_BITS {
            return None;
        }
        Some(Self { num, den })
    }

    pub fn from_bigint(n: BigInt) -> Self {
        Self {
            num: n,
            den: BigInt::one(),
        }
    }

    pub fn from_i64(n: i64) -> Self {
        Self::from_bigint(BigInt::from(n))
    }

    pub fn zero() -> Self {
        Self::from_i64(0)
    }

    pub fn one() -> Self {
        Self::from_i64(1)
    }

    pub fn half() -> Self {
        Self {
            num: BigInt::one(),
            den: BigInt::from(2u32),
        }
    }

    pub fn num(&self) -> &BigInt {
        &self.num
    }

    pub fn den(&self) -> &BigInt {
        &self.den
    }

    pub fn is_zero(&self) -> bool {
        self.num.is_zero()
    }

    pub fn is_one(&self) -> bool {
        self.num.is_one() && self.den.is_one()
    }

    pub fn is_negative(&self) -> bool {
        self.num.is_negative()
    }

    pub fn is_positive(&self) -> bool {
        self.num.is_positive()
    }

    pub fn is_integer(&self) -> bool {
        self.den.is_one()
    }

    pub fn signum(&self) -> i8 {
        if self.num.is_zero() {
            0
        } else if self.num.is_negative() {
            -1
        } else {
            1
        }
    }

    pub fn neg(&self) -> Self {
        Self {
            num: -&self.num,
            den: self.den.clone(),
        }
    }

    pub fn abs(&self) -> Self {
        Self {
            num: self.num.abs(),
            den: self.den.clone(),
        }
    }

    pub fn add(&self, other: &Self) -> Option<Self> {
        let num = &self.num * &other.den + &other.num * &self.den;
        let den = &self.den * &other.den;
        Self::new(num, den)
    }

    pub fn sub(&self, other: &Self) -> Option<Self> {
        let num = &self.num * &other.den - &other.num * &self.den;
        let den = &self.den * &other.den;
        Self::new(num, den)
    }

    pub fn mul(&self, other: &Self) -> Option<Self> {
        let num = &self.num * &other.num;
        let den = &self.den * &other.den;
        Self::new(num, den)
    }

    pub fn div(&self, other: &Self) -> Option<Self> {
        if other.is_zero() {
            return None;
        }
        let num = &self.num * &other.den;
        let den = &self.den * &other.num;
        Self::new(num, den)
    }

    pub fn inv(&self) -> Option<Self> {
        if self.is_zero() {
            return None;
        }
        Self::new(self.den.clone(), self.num.clone())
    }

    /// Integer power `self^exp` if within `MAX_SIZE_BITS`.
    pub fn pow_i32(&self, exp: i32) -> Option<Self> {
        if exp == 0 {
            return Some(Self::one());
        }
        if self.is_zero() {
            return if exp > 0 { Some(Self::zero()) } else { None };
        }
        let (base_n, base_d, abs_e) = if exp > 0 {
            (self.num.clone(), self.den.clone(), exp as u32)
        } else {
            if self.num.is_negative() {
                (-&self.den, -&self.num, exp.unsigned_abs())
            } else {
                (self.den.clone(), self.num.clone(), exp.unsigned_abs())
            }
        };
        // Pre-check bit blowup before allocating huge BigInts.
        let est_bits = (base_n.magnitude().bits() + base_d.magnitude().bits())
            .saturating_mul(abs_e as u64);
        if !base_d.is_one() && est_bits > MAX_SIZE_BITS + 64 {
            return None;
        }
        // Also cap giant integer powers at a reasonable size for BoundedRational.
        if base_n.magnitude().bits().saturating_mul(abs_e as u64) > 50_000 {
            return None;
        }
        Self::new(base_n.pow(abs_e), base_d.pow(abs_e))
    }

    /// Exact rational square root if both numerator and denominator are perfect squares.
    pub fn exact_sqrt(&self) -> Option<Self> {
        if self.is_negative() {
            return None;
        }
        let rn = self.num.sqrt();
        if &rn * &rn != self.num {
            return None;
        }
        let rd = self.den.sqrt();
        if &rd * &rd != self.den {
            return None;
        }
        Some(Self { num: rn, den: rd })
    }

    /// Parse a decimal literal (with optional scientific exponent like `1.25e-100`).
    /// Returns `None` if malformed or if the exact rational exceeds `MAX_SIZE_BITS`.
    pub fn from_decimal_str(s: &str) -> Option<Self> {
        let s = s.trim();
        if s.is_empty() {
            return None;
        }
        let (mantissa, exp) = if let Some(idx) = s.find(['e', 'E']) {
            let e = s[idx + 1..].parse::<i64>().ok()?;
            (&s[..idx], e)
        } else {
            (s, 0i64)
        };
        let (neg, body) = if let Some(rest) = mantissa.strip_prefix('-') {
            (true, rest)
        } else if let Some(rest) = mantissa.strip_prefix('+') {
            (false, rest)
        } else {
            (false, mantissa)
        };
        let (int_part, frac_part) = match body.split_once('.') {
            Some((a, b)) => (a, b),
            None => (body, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits = format!("{int_part}{frac_part}");
        let mut num = BigInt::parse_bytes(digits.as_bytes(), 10)?;
        if neg {
            num = -num;
        }
        if num.is_zero() {
            return Some(Self::zero());
        }
        let total_exp = exp.checked_sub(frac_part.len() as i64)?;
        let ten = BigInt::from(10u32);
        if total_exp >= 0 {
            if total_exp > 15_000 {
                return None;
            }
            let factor = ten.pow(total_exp as u32);
            Self::new(num * factor, BigInt::one())
        } else {
            let neg_exp = (-total_exp) as u64;
            if neg_exp.saturating_mul(4) > MAX_SIZE_BITS {
                return None;
            }
            let den = ten.pow(neg_exp as u32);
            Self::new(num, den)
        }
    }

    /// Convert to a Constructive Real (`CR`).
    pub fn to_cr(&self) -> CR {
        if self.den.is_one() {
            CR::from_bigint(self.num.clone())
        } else {
            CR::from_bigint(self.num.clone()).div(&CR::from_bigint(self.den.clone()))
        }
    }

    /// Number of digits to the right of the decimal point needed for an exact
    /// decimal representation, or `None` if the decimal expansion is infinite.
    ///
    /// A reduced fraction `num / den` terminates in base 10 iff `den = 2^a * 5^b`,
    /// in which case it requires `max(a, b)` digits after the decimal point.
    pub fn digits_required(&self) -> Option<usize> {
        if self.num.is_zero() || self.den.is_one() {
            return Some(0);
        }
        let mut d = self.den.clone();
        let two = BigInt::from(2u32);
        let five = BigInt::from(5u32);
        let mut twos = 0usize;
        while (&d % &two).is_zero() {
            d >>= 1;
            twos += 1;
        }
        let mut fives = 0usize;
        while (&d % &five).is_zero() {
            d /= &five;
            fives += 1;
        }
        if d.is_one() {
            Some(twos.max(fives))
        } else {
            None
        }
    }

    /// Exact decimal string for a terminating rational (`digits_required() == Some(d)`).
    pub fn to_exact_decimal(&self) -> Option<String> {
        let frac_digits = self.digits_required()?;
        if self.num.is_zero() {
            return Some("0".to_owned());
        }
        if frac_digits == 0 {
            return Some(self.num.to_string());
        }
        let neg = self.num.is_negative();
        let ten_pow = BigInt::from(10u32).pow(frac_digits as u32);
        let scaled = (self.num.abs() * ten_pow) / &self.den;
        let s = scaled.to_string();
        let out = if s.len() <= frac_digits {
            let zeros = "0".repeat(frac_digits - s.len());
            format!("0.{zeros}{s}")
        } else {
            let split = s.len() - frac_digits;
            format!("{}.{}", &s[..split], &s[split..])
        };
        let trimmed = out.trim_end_matches('0').trim_end_matches('.');
        if neg {
            Some(format!("-{trimmed}"))
        } else {
            Some(trimmed.to_owned())
        }
    }

    /// Exact truncated decimal string with `digits` places after the decimal point.
    pub fn to_truncated_decimal(&self, digits: usize) -> String {
        if self.num.is_zero() {
            return if digits == 0 {
                "0".to_owned()
            } else {
                format!("0.{}", "0".repeat(digits))
            };
        }
        let neg = self.num.is_negative();
        let ten_pow = BigInt::from(10u32).pow(digits as u32);
        let scaled = (self.num.abs() * ten_pow) / &self.den;
        let s = scaled.to_string();
        let body = if digits == 0 {
            s
        } else if s.len() <= digits {
            let zeros = "0".repeat(digits - s.len());
            format!("0.{zeros}{s}")
        } else {
            let split = s.len() - digits;
            format!("{}.{}", &s[..split], &s[split..])
        };
        if neg && scaled != BigInt::zero() {
            format!("-{body}")
        } else {
            body
        }
    }

    /// Floor integer `floor(self)`.
    pub fn floor_bigint(&self) -> BigInt {
        self.num.div_floor(&self.den)
    }

    /// Check if `self` is an exact power of 10 (`10^k`, `k` integer).
    pub fn exact_log10(&self) -> Option<i32> {
        if !self.is_positive() {
            return None;
        }
        let ten = BigInt::from(10u32);
        if self.den.is_one() {
            let mut n = self.num.clone();
            let mut k = 0i32;
            while !n.is_one() {
                let (q, r) = n.div_rem(&ten);
                if !r.is_zero() {
                    return None;
                }
                n = q;
                k += 1;
            }
            Some(k)
        } else if self.num.is_one() {
            let mut d = self.den.clone();
            let mut k = 0i32;
            while !d.is_one() {
                let (q, r) = d.div_rem(&ten);
                if !r.is_zero() {
                    return None;
                }
                d = q;
                k -= 1;
            }
            Some(k)
        } else {
            None
        }
    }

    /// Check if `a` and `b` (> 1) satisfy `a^m == b^n` for some positive integers `m, n`
    /// using the gcd-like division algorithm from Boehm PLDI 2020 §6.1.
    pub fn same_log_base(a: &Self, b: &Self) -> bool {
        if a == b {
            return true;
        }
        // Only handle integer cases cleanly; rational cases reduce if num/den match.
        if !a.is_integer() || !b.is_integer() {
            return false;
        }
        let mut x = a.num.clone();
        let mut y = b.num.clone();
        if x <= BigInt::one() || y <= BigInt::one() {
            return false;
        }
        while x != y {
            if x < y {
                std::mem::swap(&mut x, &mut y);
            }
            let (q, r) = x.div_rem(&y);
            if !r.is_zero() {
                return false;
            }
            x = q;
        }
        true
    }

    /// Convert to `i32` if exact integer in range.
    pub fn to_i32(&self) -> Option<i32> {
        if self.den.is_one() {
            self.num.to_i32()
        } else {
            None
        }
    }
}

impl Ord for BoundedRational {
    fn cmp(&self, other: &Self) -> Ordering {
        (&self.num * &other.den).cmp(&(&other.num * &self.den))
    }
}

impl PartialOrd for BoundedRational {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for BoundedRational {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den.is_one() {
            write!(f, "{}", self.num)
        } else {
            write!(f, "{}/{}", self.num, self.den)
        }
    }
}
