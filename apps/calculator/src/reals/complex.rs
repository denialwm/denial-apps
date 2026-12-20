//! Exact complex arithmetic (`a + bi`) built on Hans-J. Boehm's `UnifiedReal`.
//!
//! Real values (`im == 0`) delegate directly to `UnifiedReal` so exact rational
//! detection, symbolic identities, and scrollable precision behave identically
//! to the real-only engine, while expressions like `√(-1) = i`, `i² = -1`,
//! `ln(-1) = iπ`, and `e^(iπ) + 1 = 0` evaluate exactly.

use num_traits::ToPrimitive;

use super::unified::{FormattedWindow, RealError, UnifiedReal};

#[derive(Clone)]
pub struct Complex {
    pub re: UnifiedReal,
    pub im: UnifiedReal,
}

impl Complex {
    pub fn new(re: UnifiedReal, im: UnifiedReal) -> Self {
        Self { re, im }
    }

    pub fn real(re: UnifiedReal) -> Self {
        Self {
            re,
            im: UnifiedReal::zero(),
        }
    }

    pub fn imag(im: UnifiedReal) -> Self {
        Self {
            re: UnifiedReal::zero(),
            im,
        }
    }

    pub fn zero() -> Self {
        Self::real(UnifiedReal::zero())
    }

    pub fn one() -> Self {
        Self::real(UnifiedReal::one())
    }

    pub fn i() -> Self {
        Self::imag(UnifiedReal::one())
    }

    pub fn pi() -> Self {
        Self::real(UnifiedReal::pi())
    }

    pub fn e() -> Self {
        Self::real(UnifiedReal::e())
    }

    pub fn from_i64(n: i64) -> Self {
        Self::real(UnifiedReal::from_i64(n))
    }

    pub fn from_decimal_str(s: &str) -> Result<Self, RealError> {
        Ok(Self::real(UnifiedReal::from_decimal_str(s)?))
    }

    // ------------------------------------------------------------ predicates

    pub fn is_real(&self) -> bool {
        self.im.definitely_zero()
    }

    pub fn is_pure_imag(&self) -> bool {
        self.re.definitely_zero() && !self.im.definitely_zero()
    }

    pub fn is_zero(&self) -> bool {
        self.re.definitely_zero() && self.im.definitely_zero()
    }

    pub fn as_real(&self) -> Option<&UnifiedReal> {
        self.is_real().then_some(&self.re)
    }

    pub fn digits_required(&self) -> Option<usize> {
        if self.is_real() {
            self.re.digits_required()
        } else if self.is_pure_imag() {
            self.im.digits_required()
        } else {
            Some(self.re.digits_required()?.max(self.im.digits_required()?))
        }
    }

    // ------------------------------------------------------------ arithmetic

    pub fn neg(&self) -> Self {
        Self::new(self.re.neg(), self.im.neg())
    }

    pub fn conj(&self) -> Self {
        Self::new(self.re.clone(), self.im.neg())
    }

    pub fn add(&self, other: &Self) -> Self {
        Self::new(self.re.add(&other.re), self.im.add(&other.im))
    }

    pub fn sub(&self, other: &Self) -> Self {
        Self::new(self.re.sub(&other.re), self.im.sub(&other.im))
    }

    pub fn mul(&self, other: &Self) -> Self {
        if self.is_real() && other.is_real() {
            return Self::real(self.re.mul(&other.re));
        }
        if self.is_real() {
            return Self::new(self.re.mul(&other.re), self.re.mul(&other.im));
        }
        if other.is_real() {
            return Self::new(self.re.mul(&other.re), self.im.mul(&other.re));
        }
        if self.is_pure_imag() && other.is_pure_imag() {
            return Self::real(self.im.mul(&other.im).neg());
        }
        let re = self.re.mul(&other.re).sub(&self.im.mul(&other.im));
        let im = self.re.mul(&other.im).add(&self.im.mul(&other.re));
        Self::new(re, im)
    }

    pub fn div(&self, other: &Self) -> Result<Self, RealError> {
        if other.is_zero() {
            return Err(RealError::DivideByZero);
        }
        if self.is_real() && other.is_real() {
            return Ok(Self::real(self.re.div(&other.re)?));
        }
        if other.is_real() {
            return Ok(Self::new(
                self.re.div(&other.re)?,
                self.im.div(&other.re)?,
            ));
        }
        if self.is_pure_imag() && other.is_pure_imag() {
            return Ok(Self::real(self.im.div(&other.im)?));
        }
        let denom = other.norm_sq();
        if denom.definitely_zero() {
            return Err(RealError::DivideByZero);
        }
        let num_re = self.re.mul(&other.re).add(&self.im.mul(&other.im));
        let num_im = self.im.mul(&other.re).sub(&self.re.mul(&other.im));
        Ok(Self::new(num_re.div(&denom)?, num_im.div(&denom)?))
    }

    pub fn norm_sq(&self) -> UnifiedReal {
        if self.is_real() {
            self.re.mul(&self.re)
        } else if self.is_pure_imag() {
            self.im.mul(&self.im)
        } else {
            self.re.mul(&self.re).add(&self.im.mul(&self.im))
        }
    }

    pub fn abs_real(&self) -> Result<UnifiedReal, RealError> {
        if self.is_real() {
            Ok(abs_real(&self.re))
        } else if self.is_pure_imag() {
            Ok(abs_real(&self.im))
        } else {
            self.norm_sq().sqrt()
        }
    }

    pub fn abs(&self) -> Result<Self, RealError> {
        Ok(Self::real(self.abs_real()?))
    }

    /// Principal argument `arg(z) ∈ (-π, π]`.
    pub fn arg(&self) -> Result<UnifiedReal, RealError> {
        let re_s = sign_fast(&self.re);
        let im_s = sign_fast(&self.im);
        if im_s == 0 {
            if re_s > 0 {
                return Ok(UnifiedReal::zero());
            } else if re_s < 0 {
                return Ok(UnifiedReal::pi());
            } else {
                return Err(RealError::Domain);
            }
        }
        if re_s == 0 {
            let half_pi = UnifiedReal::pi().div(&UnifiedReal::from_i64(2))?;
            return Ok(if im_s > 0 { half_pi } else { half_pi.neg() });
        }
        let ratio = self.im.div(&self.re)?;
        let base = ratio.atan();
        if re_s > 0 {
            Ok(base)
        } else if im_s > 0 {
            Ok(base.add(&UnifiedReal::pi()))
        } else {
            Ok(base.sub(&UnifiedReal::pi()))
        }
    }

    // ---------------------------------------------------- transcendentals

    pub fn sqrt(&self) -> Result<Self, RealError> {
        if self.is_real() {
            let s = sign_fast(&self.re);
            if s >= 0 {
                return Ok(Self::real(self.re.sqrt()?));
            }
            return Ok(Self::imag(self.re.neg().sqrt()?));
        }
        let r = self.abs_real()?;
        let two = UnifiedReal::from_i64(2);
        let u = r.add(&self.re).div(&two)?.sqrt()?;
        let v_mag = r.sub(&self.re).div(&two)?.sqrt()?;
        let v = if sign_fast(&self.im) < 0 {
            v_mag.neg()
        } else {
            v_mag
        };
        Ok(Self::new(u, v))
    }

    pub fn exp(&self) -> Result<Self, RealError> {
        if self.is_real() {
            return Ok(Self::real(self.re.exp()));
        }
        let scale = if self.re.definitely_zero() {
            UnifiedReal::one()
        } else {
            self.re.exp()
        };
        let cos_b = self.im.cos();
        let sin_b = self.im.sin();
        Ok(Self::new(scale.mul(&cos_b), scale.mul(&sin_b)))
    }

    pub fn ln(&self) -> Result<Self, RealError> {
        if self.is_zero() {
            return Err(RealError::Domain);
        }
        if self.is_real() {
            let s = sign_fast(&self.re);
            if s > 0 {
                return Ok(Self::real(self.re.ln()?));
            }
            if s < 0 {
                return Ok(Self::new(self.re.neg().ln()?, UnifiedReal::pi()));
            }
            return Err(RealError::Domain);
        }
        let r = self.abs_real()?;
        let theta = self.arg()?;
        Ok(Self::new(r.ln()?, theta))
    }

    pub fn log10(&self) -> Result<Self, RealError> {
        if self.is_real() && sign_fast(&self.re) > 0 {
            return Ok(Self::real(self.re.log10()?));
        }
        let ln10 = UnifiedReal::from_i64(10).ln()?;
        self.ln()?.div(&Self::real(ln10))
    }

    pub fn pow(&self, exp: &Self) -> Result<Self, RealError> {
        // Real fast path (preserves exact rational/sqrt/exp properties).
        if self.is_real() && exp.is_real() {
            if let Ok(r) = self.re.pow(&exp.re) {
                return Ok(Self::real(r));
            }
            // Negative base with fractional exponent (e.g. `(-1)^0.5 = i`) falls through.
        }
        // Exact integer power via binary exponentiation (keeps `(1+i)^4 = -4`, `i^2 = -1`).
        if let Some(n) = exp
            .as_real()
            .and_then(UnifiedReal::as_rational)
            .and_then(|r| r.is_integer().then(|| r.num()))
            .and_then(|i| i.to_i64())
        {
            if n.abs() <= 1024 {
                return self.pow_int(n);
            }
        }
        if self.is_zero() {
            if exp.is_real() && sign_fast(&exp.re) > 0 {
                return Ok(Self::zero());
            }
            return Err(RealError::Domain);
        }
        exp.mul(&self.ln()?).exp()
    }

    fn pow_int(&self, n: i64) -> Result<Self, RealError> {
        if n == 0 {
            return Ok(Self::one());
        }
        if n < 0 {
            return Self::one().div(&self.pow_int(-n)?);
        }
        let mut base = self.clone();
        let mut acc = Self::one();
        let mut e = n as u64;
        while e > 0 {
            if e & 1 == 1 {
                acc = acc.mul(&base);
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base);
            }
        }
        Ok(acc)
    }

    pub fn deg_to_rad(&self) -> Self {
        Self::new(self.re.deg_to_rad(), self.im.deg_to_rad())
    }

    pub fn rad_to_deg(&self) -> Self {
        Self::new(self.re.rad_to_deg(), self.im.rad_to_deg())
    }

    pub fn sin(&self) -> Result<Self, RealError> {
        if self.is_real() {
            return Ok(Self::real(self.re.sin()));
        }
        let eb = self.im.exp();
        let emb = self.im.neg().exp();
        let two = UnifiedReal::from_i64(2);
        let cosh_b = eb.add(&emb).div(&two)?;
        let sinh_b = eb.sub(&emb).div(&two)?;
        Ok(Self::new(
            self.re.sin().mul(&cosh_b),
            self.re.cos().mul(&sinh_b),
        ))
    }

    pub fn cos(&self) -> Result<Self, RealError> {
        if self.is_real() {
            return Ok(Self::real(self.re.cos()));
        }
        let eb = self.im.exp();
        let emb = self.im.neg().exp();
        let two = UnifiedReal::from_i64(2);
        let cosh_b = eb.add(&emb).div(&two)?;
        let sinh_b = eb.sub(&emb).div(&two)?;
        Ok(Self::new(
            self.re.cos().mul(&cosh_b),
            self.re.sin().mul(&sinh_b).neg(),
        ))
    }

    pub fn tan(&self) -> Result<Self, RealError> {
        if self.is_real() {
            return Ok(Self::real(self.re.tan()?));
        }
        self.sin()?.div(&self.cos()?)
    }

    pub fn asin(&self) -> Result<Self, RealError> {
        if self.is_real() {
            if let Ok(r) = self.re.asin() {
                return Ok(Self::real(r));
            }
        }
        // -i * ln(i*z + sqrt(1 - z^2))
        let iz = Self::i().mul(self);
        let root = Self::one().sub(&self.mul(self)).sqrt()?;
        let inside = iz.add(&root);
        Ok(Self::i().neg().mul(&inside.ln()?))
    }

    pub fn acos(&self) -> Result<Self, RealError> {
        if self.is_real() {
            if let Ok(r) = self.re.acos() {
                return Ok(Self::real(r));
            }
        }
        let half_pi = Self::real(UnifiedReal::pi().div(&UnifiedReal::from_i64(2))?);
        Ok(half_pi.sub(&self.asin()?))
    }

    pub fn atan(&self) -> Result<Self, RealError> {
        if self.is_real() {
            return Ok(Self::real(self.re.atan()));
        }
        // (i/2) * ln((i + z) / (i - z))
        let i = Self::i();
        let ratio = i.add(self).div(&i.sub(self))?;
        let half_i = Self::imag(UnifiedReal::one().div(&UnifiedReal::from_i64(2))?);
        Ok(half_i.mul(&ratio.ln()?))
    }

    // ------------------------------------------------------------ formatting

    pub fn exact_symbolic_label(&self) -> Option<String> {
        if self.is_real() {
            return self.re.exact_symbolic_label();
        }
        if self.is_pure_imag() {
            if let Some(sym) = self.im.exact_symbolic_label() {
                return Some(format!("{sym}i"));
            }
            return None;
        }
        None
    }

    pub fn format_window(&self, max_chars: usize, scroll_offset: usize) -> FormattedWindow {
        if self.is_real() {
            return self.re.format_window(max_chars, scroll_offset);
        }
        if self.is_pure_imag() {
            if self.im.is_comparable(&UnifiedReal::one())
                && self.im.exact_compare(&UnifiedReal::one()) == std::cmp::Ordering::Equal
            {
                return FormattedWindow {
                    text: "i".to_owned(),
                    can_scroll_left: false,
                    can_scroll_right: false,
                    max_scroll: Some(0),
                    is_exact_decimal: true,
                };
            }
            let neg_one = UnifiedReal::from_i64(-1);
            if self.im.is_comparable(&neg_one)
                && self.im.exact_compare(&neg_one) == std::cmp::Ordering::Equal
            {
                return FormattedWindow {
                    text: "-i".to_owned(),
                    can_scroll_left: false,
                    can_scroll_right: false,
                    max_scroll: Some(0),
                    is_exact_decimal: true,
                };
            }
            let mut w = self
                .im
                .format_window(max_chars.saturating_sub(1).max(6), scroll_offset);
            w.text.push('i');
            return w;
        }
        // General `a + bi` or `a - bi`.
        let half = (max_chars.saturating_sub(4) / 2).max(5);
        let re_w = self.re.format_window(half, 0);
        let re_str = re_w.text;
        let im_neg = sign_fast(&self.im) < 0;
        let im_abs = abs_real(&self.im);
        let im_is_one = im_abs.is_comparable(&UnifiedReal::one())
            && im_abs.exact_compare(&UnifiedReal::one()) == std::cmp::Ordering::Equal;
        let op = if im_neg { " - " } else { " + " };
        let (text, im_exact) = if im_is_one {
            (format!("{re_str}{op}i"), true)
        } else {
            let im_w = im_abs.format_window(half, 0);
            (format!("{re_str}{op}{}i", im_w.text), im_w.is_exact_decimal)
        };
        FormattedWindow {
            text,
            can_scroll_left: false,
            can_scroll_right: false,
            max_scroll: Some(0),
            is_exact_decimal: re_w.is_exact_decimal && im_exact,
        }
    }
}

fn abs_real(x: &UnifiedReal) -> UnifiedReal {
    if sign_fast(x) < 0 {
        x.neg()
    } else {
        x.clone()
    }
}

fn sign_fast(x: &UnifiedReal) -> i8 {
    if x.definitely_zero() {
        return 0;
    }
    let zero = UnifiedReal::zero();
    if x.is_comparable(&zero) {
        return match x.exact_compare(&zero) {
            std::cmp::Ordering::Less => -1,
            std::cmp::Ordering::Equal => 0,
            std::cmp::Ordering::Greater => 1,
        };
    }
    x.to_cr().signum_at(-200)
}
