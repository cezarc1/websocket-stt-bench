//! Deterministic JSON output for verdict files: object keys sorted, times
//! printed as milliseconds with exactly three decimals (from integer
//! microseconds, so no float rounding), rates with exactly nine.

use std::{collections::BTreeMap, fmt::Write as _};

#[derive(Debug, Clone)]
pub enum J {
    Null,
    Bool(bool),
    U(u64),
    /// A duration in microseconds, printed as milliseconds.
    Ms(i64),
    Rate(f64),
    S(String),
    A(Vec<Self>),
    O(BTreeMap<&'static str, Self>),
}

impl J {
    pub fn obj<const N: usize>(pairs: [(&'static str, Self); N]) -> Self {
        Self::O(pairs.into_iter().collect())
    }

    pub fn ms(value: Option<i64>) -> Self {
        value.map_or(Self::Null, Self::Ms)
    }

    pub fn u(value: Option<u64>) -> Self {
        value.map_or(Self::Null, Self::U)
    }

    pub fn s(value: &str) -> Self {
        Self::S(value.to_string())
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(value) => out.push_str(if *value { "true" } else { "false" }),
            Self::U(value) => {
                let _ = write!(out, "{value}");
            }
            Self::Ms(us) => out.push_str(&format_ms(*us)),
            Self::Rate(value) => {
                if value.is_finite() {
                    let _ = write!(out, "{value:.9}");
                } else {
                    out.push_str("null");
                }
            }
            Self::S(text) => write_string(out, text),
            Self::A(items) => {
                out.push('[');
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Self::O(fields) => {
                out.push('{');
                for (index, (key, value)) in fields.iter().enumerate() {
                    if index > 0 {
                        out.push(',');
                    }
                    write_string(out, key);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
        }
    }
}

/// Microseconds as milliseconds with three decimals, e.g. `1080000` ->
/// `1080.000`.
pub fn format_ms(us: i64) -> String {
    let sign = if us < 0 { "-" } else { "" };
    let magnitude = us.unsigned_abs();
    format!("{sign}{}.{:03}", magnitude / 1_000, magnitude % 1_000)
}

fn write_string(out: &mut String, text: &str) {
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if u32::from(c) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_decimals_and_sorted_keys() {
        let value = J::obj([
            ("zeta", J::Ms(1_080_000)),
            ("alpha", J::Rate(0.25)),
            ("neg", J::Ms(-1_500)),
            ("tiny", J::Ms(7)),
            ("list", J::A(vec![J::U(3), J::Null, J::Bool(true)])),
            ("text", J::s("a\"b\\c\n\u{1}")),
            ("nan", J::Rate(f64::NAN)),
        ]);
        assert_eq!(
            value.render(),
            "{\"alpha\":0.250000000,\"list\":[3,null,true],\"nan\":null,\"neg\":-1.500,\
             \"text\":\"a\\\"b\\\\c\\n\\u0001\",\"tiny\":0.007,\"zeta\":1080.000}\n"
        );
        let parsed: serde_json::Value = serde_json::from_str(&value.render()).unwrap();
        assert_eq!(parsed["text"], "a\"b\\c\n\u{1}");
    }
}
