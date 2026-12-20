//! A safe, exact-real arithmetic evaluator for the calculator, powered by
//! Hans-J. Boehm's `UnifiedReal` (CACM 2017, PLDI 2020).
//!
//! Supports numbers and decimals (including scientific notation), parentheses,
//! unary signs, percentages, `+ − × ÷ ^`, implicit multiplication (`2(3+4)`,
//! `2π`, `2√3`), constants (`π`, `e`, `Ans`), and scientific functions
//! (`√`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `ln`, `log`).

use std::fmt;

use crate::reals::{Complex, FormattedWindow, RealError};

/// Angle unit for trigonometric functions.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum AngleMode {
    #[default]
    Rad,
    Deg,
}

impl AngleMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rad => "RAD",
            Self::Deg => "DEG",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Rad => Self::Deg,
            Self::Deg => Self::Rad,
        }
    }
}

/// What can go wrong while working out an expression.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum CalcError {
    #[default]
    Empty,
    Incomplete,
    Unbalanced,
    Unexpected(char),
    InvalidNumber,
    DivideByZero,
    Domain,
    Overflow,
}

impl CalcError {
    /// What the display says beneath the expression.
    pub fn message(self) -> &'static str {
        match self {
            Self::Empty => "Enter a calculation",
            Self::Incomplete => "Incomplete expression",
            Self::Unbalanced => "Unbalanced parentheses",
            Self::Unexpected(_) => "Unexpected symbol",
            Self::InvalidNumber => "That is not a number",
            Self::DivideByZero => "Cannot divide by zero",
            Self::Domain => "Undefined result",
            Self::Overflow => "Result is out of range",
        }
    }
}

impl From<RealError> for CalcError {
    fn from(err: RealError) -> Self {
        match err {
            RealError::DivideByZero => Self::DivideByZero,
            RealError::Domain => Self::Domain,
            RealError::Overflow => Self::Overflow,
        }
    }
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// Replaces pretty keypad symbols and whitespace with a normalized form.
fn normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '×' | '·' | '⋅' => out.push('*'),
            '÷' => out.push('/'),
            '−' | '–' | '—' => out.push('-'),
            '，' | ',' => {}
            'π' => {
                if out.ends_with(|c: char| c.is_ascii_alphabetic()) {
                    out.push('*');
                }
                out.push_str("pi");
                if chars
                    .get(i + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic() || *c == 'π' || *c == '√')
                {
                    out.push('*');
                }
            }
            '√' => {
                if out.ends_with(|c: char| c.is_ascii_alphabetic()) {
                    out.push('*');
                }
                out.push_str("sqrt");
            }
            // `sin⁻¹`, `cos⁻¹`, `tan⁻¹`
            '⁻' if chars.get(i + 1) == Some(&'¹') => {
                // Rewrite trailing `sin`, `cos`, `tan` to `asin`, `acos`, `atan`.
                if out.ends_with("sin") {
                    let cut = out.len() - 3;
                    out.insert(cut, 'a');
                } else if out.ends_with("cos") {
                    let cut = out.len() - 3;
                    out.insert(cut, 'a');
                } else if out.ends_with("tan") {
                    let cut = out.len() - 3;
                    out.insert(cut, 'a');
                } else {
                    out.push_str("^-1");
                }
                i += 1;
            }
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
        i += 1;
    }
    out
}

/// Evaluates `input` into an exact `Complex` number (real when `im == 0`).
pub fn evaluate(
    input: &str,
    angle_mode: AngleMode,
    ans: Option<&Complex>,
) -> Result<Complex, CalcError> {
    let expression = normalize(input);
    let mut parser = Parser {
        bytes: expression.as_bytes(),
        pos: 0,
        angle_mode,
        ans,
    };
    parser.skip_space();
    if parser.at_end() {
        return Err(CalcError::Empty);
    }
    let value = parser.expression()?;
    parser.skip_space();
    if !parser.at_end() {
        return Err(match parser.peek() {
            Some(b')') => CalcError::Unbalanced,
            Some(other) => CalcError::Unexpected(other as char),
            None => CalcError::Incomplete,
        });
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    angle_mode: AngleMode,
    ans: Option<&'a Complex>,
}

impl Parser<'_> {
    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn at_end(&self) -> bool {
        self.pos >= self.bytes.len()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn starts_implicit_factor(&self) -> bool {
        matches!(self.peek(), Some(b'(' | b'a'..=b'z' | b'A'..=b'Z'))
    }

    fn expression(&mut self) -> Result<Complex, CalcError> {
        let mut value = self.term()?;
        loop {
            self.skip_space();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    let right = self.term()?;
                    value = value.add(&right);
                }
                Some(b'-') => {
                    self.pos += 1;
                    let right = self.term()?;
                    value = value.sub(&right);
                }
                _ => break,
            }
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<Complex, CalcError> {
        let mut value = self.unary()?;
        loop {
            self.skip_space();
            let op = match self.peek() {
                Some(b'*') => {
                    self.pos += 1;
                    Some(b'*')
                }
                Some(b'/') => {
                    self.pos += 1;
                    Some(b'/')
                }
                // `2(3+4)`, `(1+2)(3+4)`, `2pi`, `2sqrt(3)`, `3sin(pi/6)`
                _ if self.starts_implicit_factor() => None,
                _ => break,
            };
            let right = self.unary()?;
            match op {
                Some(b'*') | None => value = value.mul(&right),
                Some(b'/') => value = value.div(&right)?,
                _ => {}
            }
        }
        Ok(value)
    }

    fn unary(&mut self) -> Result<Complex, CalcError> {
        self.skip_space();
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(self.unary()?.neg())
            }
            _ => self.power(),
        }
    }

    /// Right-associative exponentiation: `2^3^2 = 2^(3^2) = 512`.
    fn power(&mut self) -> Result<Complex, CalcError> {
        let base = self.postfix()?;
        self.skip_space();
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.unary()?;
            Ok(base.pow(&exp)?)
        } else {
            Ok(base)
        }
    }

    fn postfix(&mut self) -> Result<Complex, CalcError> {
        let mut value = self.primary()?;
        loop {
            self.skip_space();
            if self.peek() == Some(b'%') {
                self.pos += 1;
                let hundred = Complex::from_i64(100);
                value = value.div(&hundred)?;
            } else {
                break;
            }
        }
        Ok(value)
    }

    fn primary(&mut self) -> Result<Complex, CalcError> {
        self.skip_space();
        let Some(next) = self.peek() else {
            return Err(CalcError::Incomplete);
        };
        if next == b'(' {
            self.pos += 1;
            let value = self.expression()?;
            self.skip_space();
            match self.peek() {
                Some(b')') => {
                    self.pos += 1;
                    return Ok(value);
                }
                _ => return Err(CalcError::Unbalanced),
            }
        }
        if next.is_ascii_digit() || next == b'.' {
            return self.number();
        }
        if next.is_ascii_alphabetic() {
            return self.ident();
        }
        if next == b')' {
            return Err(CalcError::Unbalanced);
        }
        Err(CalcError::Unexpected(next as char))
    }

    fn ident(&mut self) -> Result<Complex, CalcError> {
        let start = self.pos;
        while matches!(self.peek(), Some(b'a'..=b'z' | b'A'..=b'Z')) {
            self.pos += 1;
        }
        let name = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| CalcError::InvalidNumber)?;
        let lower = name.to_ascii_lowercase();
        match lower.as_str() {
            "pi" => Ok(Complex::pi()),
            "e" => Ok(Complex::e()),
            "i" => Ok(Complex::i()),
            "ans" => self.ans.cloned().ok_or(CalcError::InvalidNumber),
            "sqrt" | "sin" | "cos" | "tan" | "asin" | "acos" | "atan" | "ln" | "log" | "abs"
            | "conj" | "re" | "im" => {
                let arg = self.func_arg()?;
                self.apply_func(&lower, arg)
            }
            _ => Err(CalcError::Unexpected(name.chars().next().unwrap_or('?'))),
        }
    }

    fn func_arg(&mut self) -> Result<Complex, CalcError> {
        self.skip_space();
        if self.peek() == Some(b'(') {
            self.pos += 1;
            let value = self.expression()?;
            self.skip_space();
            match self.peek() {
                Some(b')') => {
                    self.pos += 1;
                    Ok(value)
                }
                _ => Err(CalcError::Unbalanced),
            }
        } else {
            // Allow `√16`, `√2`, `sin π` without parentheses.
            self.unary()
        }
    }

    fn apply_func(&self, name: &str, arg: Complex) -> Result<Complex, CalcError> {
        match name {
            "sqrt" => Ok(arg.sqrt()?),
            "ln" => Ok(arg.ln()?),
            "log" => Ok(arg.log10()?),
            "abs" => Ok(arg.abs()?),
            "conj" => Ok(arg.conj()),
            "re" => Ok(Complex::real(arg.re)),
            "im" => Ok(Complex::real(arg.im)),
            "sin" => {
                let rad = match self.angle_mode {
                    AngleMode::Rad => arg,
                    AngleMode::Deg => arg.deg_to_rad(),
                };
                Ok(rad.sin()?)
            }
            "cos" => {
                let rad = match self.angle_mode {
                    AngleMode::Rad => arg,
                    AngleMode::Deg => arg.deg_to_rad(),
                };
                Ok(rad.cos()?)
            }
            "tan" => {
                let rad = match self.angle_mode {
                    AngleMode::Rad => arg,
                    AngleMode::Deg => arg.deg_to_rad(),
                };
                Ok(rad.tan()?)
            }
            "asin" => {
                let rad = arg.asin()?;
                Ok(match self.angle_mode {
                    AngleMode::Rad => rad,
                    AngleMode::Deg => rad.rad_to_deg(),
                })
            }
            "acos" => {
                let rad = arg.acos()?;
                Ok(match self.angle_mode {
                    AngleMode::Rad => rad,
                    AngleMode::Deg => rad.rad_to_deg(),
                })
            }
            "atan" => {
                let rad = arg.atan()?;
                Ok(match self.angle_mode {
                    AngleMode::Rad => rad,
                    AngleMode::Deg => rad.rad_to_deg(),
                })
            }
            _ => Err(CalcError::InvalidNumber),
        }
    }

    fn number(&mut self) -> Result<Complex, CalcError> {
        let start = self.pos;
        let mut digits = 0;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
            digits += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return Err(CalcError::InvalidNumber);
        }
        // Scientific notation literal (e.g. `1e-100`, `1.25E20`), only when followed
        // by an optional sign and digits so `2e` still parses as `2 * e`!
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let exponent_start = self.pos;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let mut exponent_digits = 0;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
                exponent_digits += 1;
            }
            if exponent_digits == 0 {
                self.pos = exponent_start;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| CalcError::InvalidNumber)?;
        Complex::from_decimal_str(text).map_err(CalcError::from)
    }
}

/// Format a `Complex` at a given display width and horizontal scroll offset.
pub fn format_window(value: &Complex, max_chars: usize, scroll_offset: usize) -> FormattedWindow {
    value.format_window(max_chars, scroll_offset)
}

/// Default compact display string for history and live previews.
pub fn format_number(value: &Complex) -> String {
    value.format_window(16, 0).text
}

/// The live preview shown under an expression: `None` for plain numbers or
/// while the expression is still incomplete.
pub fn preview(input: &str, angle_mode: AngleMode, ans: Option<&Complex>) -> Option<String> {
    let has_operation = input.chars().any(|ch| {
        matches!(
            ch,
            '+' | '−' | '-' | '×' | '*' | '÷' | '/' | '%' | '(' | ')' | '^' | '√' | 'π'
        ) || ch.is_ascii_alphabetic()
    });
    if !has_operation {
        return None;
    }
    evaluate(input, angle_mode, ans)
        .ok()
        .map(|val| format_number(&val))
}

/// Pretty operators for the display and history: ASCII `-` becomes `−`.
pub fn pretty(text: &str) -> String {
    text.replace('-', "−")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_rad(input: &str) -> Complex {
        evaluate(input, AngleMode::Rad, None).unwrap()
    }

    fn eval_deg(input: &str) -> Complex {
        evaluate(input, AngleMode::Deg, None).unwrap()
    }

    #[test]
    fn precedence_and_parentheses() {
        assert_eq!(format_number(&eval_rad("2+3×4")), "14");
        assert_eq!(format_number(&eval_rad("(2+3)×4")), "20");
        assert_eq!(format_number(&eval_rad("10−3−2")), "5");
        assert_eq!(format_number(&eval_rad("24÷6÷2")), "2");
        assert_eq!(format_number(&eval_rad("2(3+4)")), "14");
        assert_eq!(format_number(&eval_rad("(1+2)(3+4)")), "21");
        assert_eq!(format_number(&eval_rad("1.5+.5")), "2");
        assert_eq!(format_number(&eval_rad("1e6+1")), "1000001");
        assert_eq!(format_number(&eval_rad("2^3^2")), "512");
    }

    #[test]
    fn signs_and_percent() {
        assert_eq!(format_number(&eval_rad("−5+2")), "-3");
        assert_eq!(format_number(&eval_rad("5×−2")), "-10");
        assert_eq!(format_number(&eval_rad("--4")), "4");
        assert_eq!(format_number(&eval_rad("50%")), "0.5");
        assert_eq!(format_number(&eval_rad("200×10%")), "20");
        assert_eq!(format_number(&eval_rad("(−2)%")), "-0.02");
    }

    #[test]
    fn errors_are_clear() {
        assert_eq!(
            evaluate("", AngleMode::Rad, None).err(),
            Some(CalcError::Empty)
        );
        assert_eq!(
            evaluate("2+", AngleMode::Rad, None).err(),
            Some(CalcError::Incomplete)
        );
        assert_eq!(
            evaluate("(2+3", AngleMode::Rad, None).err(),
            Some(CalcError::Unbalanced)
        );
        assert_eq!(
            evaluate("2+3)", AngleMode::Rad, None).err(),
            Some(CalcError::Unbalanced)
        );
        assert_eq!(
            evaluate("2÷0", AngleMode::Rad, None).err(),
            Some(CalcError::DivideByZero)
        );
        assert_eq!(
            evaluate("ln(0)", AngleMode::Rad, None).err(),
            Some(CalcError::Domain)
        );
        assert_eq!(
            evaluate("tan(π/2)", AngleMode::Rad, None).err(),
            Some(CalcError::Domain)
        );
        assert_eq!(
            evaluate("2+oops", AngleMode::Rad, None).err(),
            Some(CalcError::Unexpected('o'))
        );
        assert_eq!(
            evaluate("1..2", AngleMode::Rad, None).err(),
            Some(CalcError::Unexpected('.'))
        );
    }

    #[test]
    fn boehm_exact_rationals_and_decimals() {
        // Exact decimal arithmetic with no binary FP error or trailing zeros.
        let v = eval_rad("0.1+0.2");
        assert_eq!(v.digits_required(), Some(1));
        assert_eq!(format_number(&v), "0.3");

        let bill = eval_rad("7.23+4.13");
        assert_eq!(bill.digits_required(), Some(2));
        let w = format_window(&bill, 14, 0);
        assert_eq!(w.text, "11.36");
        assert!(w.is_exact_decimal);
        assert!(!w.can_scroll_right);

        // (1/3) * 3 == 1 exactly!
        let one = eval_rad("(1÷3)×3");
        assert_eq!(one.digits_required(), Some(0));
        assert_eq!(format_number(&one), "1");

        // 1/3 is non-terminating and scrollable with exact fraction label.
        let third = eval_rad("1÷3");
        assert_eq!(third.digits_required(), None);
        assert_eq!(third.exact_symbolic_label().as_deref(), Some("1/3"));
        let w0 = format_window(&third, 12, 0);
        assert_eq!(w0.text, "0.3333333333");
        assert!(w0.can_scroll_right);
        let w5 = format_window(&third, 12, 5);
        assert!(w5.text.starts_with('…'));
        assert!(w5.text.contains("E-"));
    }

    #[test]
    fn boehm_pldi_2020_symbolic_identities() {
        // (sqrt(17))^2 == 17 exactly (PLDI 2020 §2)
        let sq = eval_rad("(√17)^2");
        assert_eq!(sq.digits_required(), Some(0));
        assert_eq!(format_number(&sq), "17");

        // ln(e^2) == 2 exactly (PLDI 2020 §7.2)
        let lne2 = eval_rad("ln(e^2)");
        assert_eq!(lne2.digits_required(), Some(0));
        assert_eq!(format_number(&lne2), "2");

        // sin(pi/6) == 0.5, sin(30 deg) == 0.5
        assert_eq!(format_number(&eval_rad("sin(π/6)")), "0.5");
        assert_eq!(format_number(&eval_deg("sin(30)")), "0.5");

        // sin(65 deg) - sin(115 deg) == 0 (PLDI 2020 §7.2)
        let diff = eval_deg("sin(65)-sin(115)");
        assert!(diff.is_zero());
        assert_eq!(format_number(&diff), "0");

        // tan(atan(10^20)) == 10^20 (CACM 2017 "A Fixed-Precision Fail")
        let tt = eval_rad("tan(atan(1e20))");
        assert!(tt.is_real() && tt.re.definitely_rational());
        assert_eq!(tt.re.to_string_truncated(0), "100000000000000000000");

        // sqrt(1 + 1e-16 - 1 - 1e-16) == 0 (CACM 2017)
        let cancel = eval_rad("√(1+1e-16-1-1e-16)");
        assert!(cancel.is_zero());
        assert_eq!(format_number(&cancel), "0");
    }

    #[test]
    fn boehm_catastrophic_cancellation_and_transcendentals() {
        // cos(10^-100) - 1 ≈ -5e-201 (PLDI 2020 §1)
        let c = eval_rad("cos(1e-100)-1");
        let w = format_window(&c, 16, 0);
        assert!(w.text.starts_with("-4.99999"), "got {}", w.text);
        assert!(w.text.ends_with("E-201"), "got {}", w.text);

        // Finite difference derivative of e^x at 1 with h = 10^-50 (CACM 2017)
        let d = eval_rad("(e^(1+1e-50)-e)/1e-50");
        assert!(d.re.to_string_truncated(10).starts_with("2.7182818284"));

        // Ramanujan's constant e^(pi * sqrt(163)) = 262537412640768743.99999999999925007...
        let ram = eval_rad("e^(π×√163)");
        let s = ram.re.to_string_truncated(15);
        assert_eq!(s, "262537412640768743.999999999999250");
    }

    #[test]
    fn exact_complex_arithmetic() {
        assert_eq!(format_number(&eval_rad("√(-1)")), "i");
        assert_eq!(format_number(&eval_rad("√(-4)")), "2i");
        assert_eq!(format_number(&eval_rad("i^2")), "-1");
        assert_eq!(format_number(&eval_rad("i^3")), "-i");
        assert_eq!(format_number(&eval_rad("i^4")), "1");
        assert_eq!(format_number(&eval_rad("(3+4i)(3-4i)")), "25");
        assert_eq!(format_number(&eval_rad("(1+i)^4")), "-4");
        assert_eq!(format_number(&eval_rad("(1+2i)+(3-5i)")), "4 - 3i");
        assert_eq!(format_number(&eval_rad("1/i")), "-i");

        // Euler's identity: e^(iπ) + 1 == 0 EXACTLY!
        let euler = eval_rad("e^(iπ)+1");
        assert!(euler.is_zero(), "euler = {}", format_number(&euler));
        assert_eq!(format_number(&euler), "0");

        // ln(-1) == iπ with exact symbolic label πi
        let ln_neg1 = eval_rad("ln(-1)");
        assert!(ln_neg1.is_pure_imag());
        assert_eq!(ln_neg1.exact_symbolic_label().as_deref(), Some("πi"));

        // i^i == e^(-π/2) ≈ 0.20787957635... (purely real!)
        let ii = eval_rad("i^i");
        assert!(ii.is_real());
        let ii_s = ii.re.to_string_truncated(12);
        assert!(ii_s.starts_with("0.20787957635"), "got {ii_s}");
    }
}
