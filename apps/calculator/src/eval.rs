//! A small, safe arithmetic evaluator for the calculator.
//!
//! It parses the expression the keypad builds instead of handing anything to
//! a scripting engine: numbers and decimals, parentheses, unary signs,
//! percentages, the four operations with their usual precedence and implicit
//! multiplication (`2(3+4)`), with no variables or functions.

use std::fmt;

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
            Self::Overflow => "Result is out of range",
        }
    }
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

/// Replaces the keypad's pretty operators and whitespace with plain ASCII.
fn normalize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '×' | '·' | '⋅' => out.push('*'),
            '÷' => out.push('/'),
            '−' | '–' | '—' => out.push('-'),
            '，' | ',' => {}
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    out
}

/// Works out `input`, or says why it cannot be worked out.
pub fn evaluate(input: &str) -> Result<f64, CalcError> {
    let expression = normalize(input);
    let mut parser = Parser {
        bytes: expression.as_bytes(),
        pos: 0,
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
    if !value.is_finite() {
        return Err(CalcError::Overflow);
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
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

    fn starts_factor(&self) -> bool {
        self.peek() == Some(b'(')
    }

    fn expression(&mut self) -> Result<f64, CalcError> {
        let mut value = self.term()?;
        loop {
            self.skip_space();
            match self.peek() {
                Some(b'+') => {
                    self.pos += 1;
                    let right = self.term()?;
                    value += right;
                }
                Some(b'-') => {
                    self.pos += 1;
                    let right = self.term()?;
                    value -= right;
                }
                _ => break,
            }
            if !value.is_finite() {
                return Err(CalcError::Overflow);
            }
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<f64, CalcError> {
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
                // `2(3+4)` and `(1+2)(3+4)` multiply without a sign.
                _ if self.starts_factor() => None,
                _ => break,
            };
            let right = self.unary()?;
            match op {
                Some(b'*') | None => value *= right,
                Some(b'/') => {
                    if right == 0.0 {
                        return Err(CalcError::DivideByZero);
                    }
                    value /= right;
                }
                _ => {}
            }
            if !value.is_finite() {
                return Err(CalcError::Overflow);
            }
        }
        Ok(value)
    }

    fn unary(&mut self) -> Result<f64, CalcError> {
        self.skip_space();
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                self.unary()
            }
            Some(b'-') => {
                self.pos += 1;
                Ok(-self.unary()?)
            }
            _ => self.postfix(),
        }
    }

    fn postfix(&mut self) -> Result<f64, CalcError> {
        let mut value = self.primary()?;
        loop {
            self.skip_space();
            if self.peek() == Some(b'%') {
                self.pos += 1;
                value *= 0.01;
            } else {
                break;
            }
        }
        Ok(value)
    }

    fn primary(&mut self) -> Result<f64, CalcError> {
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
        if next == b')' {
            return Err(CalcError::Unbalanced);
        }
        Err(CalcError::Unexpected(next as char))
    }

    fn number(&mut self) -> Result<f64, CalcError> {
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
        // A scientific result can be reused as the start of the next sum.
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
        let value = text.parse::<f64>().map_err(|_| CalcError::InvalidNumber)?;
        if !value.is_finite() {
            return Err(CalcError::Overflow);
        }
        Ok(value)
    }
}

/// A result short enough to read on a phone: at most 12 significant digits,
/// no trailing zeros, and scientific notation only for very large or very
/// small values.
pub fn format_number(value: f64) -> String {
    if !value.is_finite() {
        return "Error".to_owned();
    }
    let abs = value.abs();
    if abs < 1e-12 {
        return "0".to_owned();
    }
    if abs >= 1e15 || abs < 1e-6 {
        let scientific = format!("{value:.10e}");
        let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
        let mantissa = trim_decimal(mantissa);
        let exponent = exponent
            .parse::<i32>()
            .map(|n| n.to_string())
            .unwrap_or_else(|_| exponent.to_owned());
        return format!("{mantissa}e{exponent}");
    }
    let magnitude = abs.log10().floor() as i32 + 1;
    let decimals = (12 - magnitude).clamp(0, 12) as usize;
    let rounded = format!("{value:.decimals$}");
    let trimmed = trim_decimal(&rounded);
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn trim_decimal(text: &str) -> &str {
    if text.contains('.') {
        let trimmed = text.trim_end_matches('0').trim_end_matches('.');
        if trimmed.is_empty() || trimmed == "-" {
            "0"
        } else {
            trimmed
        }
    } else {
        text
    }
}

/// The live preview shown under an expression: `None` for plain numbers or
/// while the expression is still incomplete.
pub fn preview(input: &str) -> Option<String> {
    let has_operation = input.chars().any(|ch| {
        matches!(
            ch,
            '+' | '−' | '-' | '×' | '*' | '÷' | '/' | '%' | '(' | ')'
        )
    });
    if !has_operation {
        return None;
    }
    evaluate(input).ok().map(format_number)
}

/// Pretty operators for the display and history: ASCII `-` becomes `−`.
pub fn pretty(text: &str) -> String {
    text.replace('-', "−")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(input: &str) -> f64 {
        evaluate(input).unwrap()
    }

    #[test]
    fn precedence_and_parentheses() {
        assert_eq!(value("2+3×4"), 14.0);
        assert_eq!(value("(2+3)×4"), 20.0);
        assert_eq!(value("10−3−2"), 5.0);
        assert_eq!(value("24÷6÷2"), 2.0);
        assert_eq!(value("2(3+4)"), 14.0);
        assert_eq!(value("(1+2)(3+4)"), 21.0);
        assert_eq!(value("1.5+.5"), 2.0);
        assert_eq!(value("1e6+1"), 1_000_001.0);
    }

    #[test]
    fn signs_and_percent() {
        assert_eq!(value("−5+2"), -3.0);
        assert_eq!(value("5×−2"), -10.0);
        assert_eq!(value("--4"), 4.0);
        assert_eq!(value("50%"), 0.5);
        assert_eq!(value("200×10%"), 20.0);
        assert_eq!(value("(−2)%"), -0.02);
    }

    #[test]
    fn errors_are_clear() {
        assert_eq!(evaluate(""), Err(CalcError::Empty));
        assert_eq!(evaluate("2+"), Err(CalcError::Incomplete));
        assert_eq!(evaluate("(2+3"), Err(CalcError::Unbalanced));
        assert_eq!(evaluate("2+3)"), Err(CalcError::Unbalanced));
        assert_eq!(evaluate("2÷0"), Err(CalcError::DivideByZero));
        assert_eq!(evaluate("2+oops"), Err(CalcError::Unexpected('o')));
        assert_eq!(evaluate("1..2"), Err(CalcError::Unexpected('.')));
    }

    #[test]
    fn results_are_tidy() {
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1.0 / 3.0), "0.333333333333");
        assert_eq!(format_number(-0.0), "0");
        assert_eq!(format_number(1e20), "1e20");
        assert_eq!(format_number(1.25e-7), "1.25e-7");
        assert_eq!(format_number(42.0), "42");
        assert_eq!(preview("12+30"), Some("42".to_owned()));
        assert_eq!(preview("12"), None);
        assert_eq!(preview("12+"), None);
    }
}
