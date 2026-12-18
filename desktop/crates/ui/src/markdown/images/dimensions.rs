#[derive(Clone, Copy, Debug)]
pub(super) struct Metrics {
    pub em: f32,
    pub rem: f32,
    pub ex: f32,
    pub cap: f32,
    pub ch: f32,
    pub ic: f32,
    pub lh: f32,
    pub rlh: f32,
    pub viewport: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
enum Unit {
    Number,
    Px,
    Percent,
    Em,
    Rem,
    Ex,
    Cap,
    Ch,
    Ic,
    Lh,
    Rlh,
    In,
    Cm,
    Mm,
    Q,
    Pt,
    Pc,
    Vw,
    Vh,
    Vmin,
    Vmax,
}

impl Unit {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "" => Self::Number,
            "px" => Self::Px,
            "%" => Self::Percent,
            "em" => Self::Em,
            "rem" => Self::Rem,
            "ex" => Self::Ex,
            "cap" => Self::Cap,
            "ch" => Self::Ch,
            "ic" => Self::Ic,
            "lh" => Self::Lh,
            "rlh" => Self::Rlh,
            "in" => Self::In,
            "cm" => Self::Cm,
            "mm" => Self::Mm,
            "q" => Self::Q,
            "pt" => Self::Pt,
            "pc" => Self::Pc,
            "vw" | "svw" | "lvw" | "dvw" | "vi" | "svi" | "lvi" | "dvi" => Self::Vw,
            "vh" | "svh" | "lvh" | "dvh" | "vb" | "svb" | "lvb" | "dvb" => Self::Vh,
            "vmin" | "svmin" | "lvmin" | "dvmin" => Self::Vmin,
            "vmax" | "svmax" | "lvmax" | "dvmax" => Self::Vmax,
            _ => return None,
        })
    }

    fn factor(self, metrics: Metrics, reference: Option<f32>) -> Option<f32> {
        Some(match self {
            Self::Number | Self::Px => 1.,
            Self::Percent => reference? / 100.,
            Self::Em => metrics.em,
            Self::Rem => metrics.rem,
            Self::Ex => metrics.ex,
            Self::Cap => metrics.cap,
            Self::Ch => metrics.ch,
            Self::Ic => metrics.ic,
            Self::Lh => metrics.lh,
            Self::Rlh => metrics.rlh,
            Self::In => 96.,
            Self::Cm => 96. / 2.54,
            Self::Mm => 96. / 25.4,
            Self::Q => 96. / 101.6,
            Self::Pt => 96. / 72.,
            Self::Pc => 16.,
            Self::Vw => metrics.viewport[0] / 100.,
            Self::Vh => metrics.viewport[1] / 100.,
            Self::Vmin => metrics.viewport[0].min(metrics.viewport[1]) / 100.,
            Self::Vmax => metrics.viewport[0].max(metrics.viewport[1]) / 100.,
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum Function {
    Calc,
    Min,
    Max,
    Clamp,
    Var,
    Env,
    Fit,
}

impl Function {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "calc" => Self::Calc,
            "min" => Self::Min,
            "max" => Self::Max,
            "clamp" => Self::Clamp,
            "var" => Self::Var,
            "env" => Self::Env,
            "fit-content" => Self::Fit,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug)]
enum Operator {
    Add,
    Subtract,
    Multiply,
    Divide,
    Negate,
}

impl Operator {
    fn priority(self) -> u8 {
        match self {
            Self::Add | Self::Subtract => 1,
            Self::Multiply | Self::Divide => 2,
            Self::Negate => 3,
        }
    }
}

#[derive(Clone, Debug)]
enum Instruction {
    Value(f32, Unit),
    Symbol(String),
    Operator(Operator),
    Function(Function, usize),
}

enum Pending {
    Operator(Operator),
    Open(Option<Function>, usize),
}

#[derive(Clone, Debug)]
pub(super) struct Dimension(Kind);

#[derive(Clone, Debug)]
enum Kind {
    Auto,
    Intrinsic,
    Stretch,
    Expression {
        instructions: Vec<Instruction>,
        math: bool,
    },
}

#[derive(Clone)]
enum Value {
    Scalar(f32),
    Length(f32),
    Symbol(String),
}

impl Value {
    fn number(&self) -> Option<(f32, bool)> {
        match self {
            Self::Scalar(value) => Some((*value, false)),
            Self::Length(value) => Some((*value, true)),
            Self::Symbol(_) => None,
        }
    }
}

impl Dimension {
    pub(super) fn parse(value: &str) -> Option<Self> {
        let bare = !value.is_empty()
            && value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
            && value.as_bytes().first()?.is_ascii_digit()
            && value.as_bytes().last()?.is_ascii_digit()
            && value.bytes().filter(|b| *b == b'.').count() <= 1;
        let value = value.trim().to_ascii_lowercase();
        match value.as_str() {
            "auto" | "initial" | "unset" | "inherit" | "revert" | "revert-layer" => {
                return Some(Self(Kind::Auto));
            }
            "min-content" | "max-content" | "fit-content" => return Some(Self(Kind::Intrinsic)),
            "stretch" => return Some(Self(Kind::Stretch)),
            _ => {}
        }
        if bare {
            let number: f32 = value.parse().ok()?;
            return number.is_finite().then_some(Self(Kind::Expression {
                instructions: vec![Instruction::Value(number, Unit::Px)],
                math: false,
            }));
        }
        let bytes = value.as_bytes();
        let mut at = 0;
        let mut operand = true;
        let mut output = Vec::new();
        let mut pending = Vec::new();
        let mut math = false;
        while at < bytes.len() {
            if bytes[at].is_ascii_whitespace() {
                at += 1;
                continue;
            }
            let ch = bytes[at];
            if operand && (ch.is_ascii_digit() || ch == b'.') {
                let start = at;
                while at < bytes.len() && (bytes[at].is_ascii_digit() || bytes[at] == b'.') {
                    at += 1;
                }
                if at < bytes.len()
                    && bytes[at] == b'e'
                    && bytes
                        .get(at + 1)
                        .is_some_and(|b| b.is_ascii_digit() || matches!(b, b'+' | b'-'))
                {
                    at += 1;
                    if bytes.get(at).is_some_and(|b| matches!(b, b'+' | b'-')) {
                        at += 1;
                    }
                    while at < bytes.len() && bytes[at].is_ascii_digit() {
                        at += 1;
                    }
                }
                let number: f32 = value[start..at].parse().ok()?;
                if !number.is_finite() {
                    return None;
                }
                let unit = at;
                while at < bytes.len() && (bytes[at].is_ascii_alphabetic() || bytes[at] == b'%') {
                    at += 1;
                }
                output.push(Instruction::Value(number, Unit::parse(&value[unit..at])?));
                operand = false;
            } else if operand
                && (ch.is_ascii_alphabetic() || (ch == b'-' && bytes.get(at + 1) == Some(&b'-')))
            {
                let start = at;
                while at < bytes.len()
                    && (bytes[at].is_ascii_alphanumeric() || matches!(bytes[at], b'-' | b'_'))
                {
                    at += 1;
                }
                let name = &value[start..at];
                if bytes.get(at) == Some(&b'(') {
                    let function = Function::parse(name)?;
                    pending.push(Pending::Open(Some(function), 0));
                    math = true;
                    at += 1;
                } else if pending.iter().any(|item| {
                    matches!(item, Pending::Open(Some(Function::Var | Function::Env), _))
                }) {
                    output.push(Instruction::Symbol(name.to_owned()));
                    operand = false;
                } else {
                    return None;
                }
            } else if ch == b'(' && operand && math {
                pending.push(Pending::Open(None, 0));
                at += 1;
            } else if ch == b')' && !operand {
                let (function, commas) = loop {
                    match pending.pop()? {
                        Pending::Operator(operator) => output.push(Instruction::Operator(operator)),
                        Pending::Open(function, commas) => break (function, commas),
                    }
                };
                if let Some(function) = function {
                    output.push(Instruction::Function(function, commas + 1));
                } else if commas != 0 {
                    return None;
                }
                at += 1;
            } else if ch == b',' && !operand {
                loop {
                    match pending.last_mut()? {
                        Pending::Open(Some(_), commas) => {
                            *commas += 1;
                            break;
                        }
                        Pending::Operator(_) => {
                            if let Some(Pending::Operator(operator)) = pending.pop() {
                                output.push(Instruction::Operator(operator));
                            }
                        }
                        _ => return None,
                    }
                }
                operand = true;
                at += 1;
            } else if matches!(ch, b'+' | b'-' | b'*' | b'/') {
                let operator = if operand {
                    match ch {
                        b'+' => {
                            at += 1;
                            continue;
                        }
                        b'-' => Operator::Negate,
                        _ => return None,
                    }
                } else {
                    if !math {
                        return None;
                    }
                    if matches!(ch, b'+' | b'-')
                        && !(at > 0
                            && bytes[at - 1].is_ascii_whitespace()
                            && bytes.get(at + 1).is_some_and(u8::is_ascii_whitespace))
                    {
                        return None;
                    }
                    match ch {
                        b'+' => Operator::Add,
                        b'-' => Operator::Subtract,
                        b'*' => Operator::Multiply,
                        _ => Operator::Divide,
                    }
                };
                while matches!(pending.last(), Some(Pending::Operator(previous)) if previous.priority() >= operator.priority())
                {
                    if let Some(Pending::Operator(previous)) = pending.pop() {
                        output.push(Instruction::Operator(previous));
                    }
                }
                pending.push(Pending::Operator(operator));
                operand = true;
                at += 1;
            } else {
                return None;
            }
        }
        if operand {
            return None;
        }
        while let Some(item) = pending.pop() {
            match item {
                Pending::Operator(operator) => output.push(Instruction::Operator(operator)),
                Pending::Open(_, _) => return None,
            }
        }
        (!output.is_empty()).then_some(Self(Kind::Expression {
            instructions: output,
            math,
        }))
    }

    pub(super) fn resolve(
        &self,
        metrics: Metrics,
        reference: Option<f32>,
        natural: f32,
    ) -> Option<f32> {
        let (instructions, math) = match &self.0 {
            Kind::Auto => return None,
            Kind::Intrinsic => return Some(natural),
            Kind::Stretch => return reference,
            Kind::Expression { instructions, math } => (instructions, *math),
        };
        let mut stack = Vec::<Value>::new();
        for instruction in instructions {
            match instruction {
                Instruction::Value(value, unit) => {
                    let value = *value * unit.factor(metrics, reference)?;
                    stack.push(if matches!(unit, Unit::Number) {
                        Value::Scalar(value)
                    } else {
                        Value::Length(value)
                    });
                }
                Instruction::Symbol(symbol) => stack.push(Value::Symbol(symbol.clone())),
                Instruction::Operator(operator) => {
                    let (right, right_length) = stack.pop()?.number()?;
                    if matches!(operator, Operator::Negate) {
                        stack.push(if right_length {
                            Value::Length(-right)
                        } else {
                            Value::Scalar(-right)
                        });
                        continue;
                    }
                    let (left, left_length) = stack.pop()?.number()?;
                    let (number, length) = match operator {
                        Operator::Add | Operator::Subtract if left_length == right_length => (
                            if matches!(operator, Operator::Add) {
                                left + right
                            } else {
                                left - right
                            },
                            left_length,
                        ),
                        Operator::Multiply if !(left_length && right_length) => {
                            (left * right, left_length || right_length)
                        }
                        Operator::Divide if right != 0. && (!right_length || left_length) => {
                            (left / right, left_length != right_length)
                        }
                        _ => return None,
                    };
                    if !number.is_finite() {
                        return None;
                    }
                    stack.push(if length {
                        Value::Length(number)
                    } else {
                        Value::Scalar(number)
                    });
                }
                Instruction::Function(function, count) => {
                    let values = stack.split_off(stack.len().checked_sub(*count)?);
                    let result = match function {
                        Function::Calc if values.len() == 1 => values[0].clone(),
                        Function::Var
                            if values.len() == 2
                                && matches!(&values[0], Value::Symbol(symbol) if symbol.starts_with("--")) =>
                        {
                            values[1].clone()
                        }
                        Function::Env if matches!(values.first(), Some(Value::Symbol(symbol)) if symbol.starts_with("safe-area-inset-")) => {
                            Value::Length(0.)
                        }
                        Function::Env if values.len() == 2 => values[1].clone(),
                        Function::Min | Function::Max | Function::Clamp | Function::Fit => {
                            let numbers = values
                                .iter()
                                .map(Value::number)
                                .collect::<Option<Vec<_>>>()?;
                            let length = numbers.first()?.1;
                            if numbers.iter().any(|(_, other)| *other != length) {
                                return None;
                            }
                            let number = match function {
                                Function::Min => {
                                    numbers.iter().map(|(n, _)| *n).reduce(f32::min)?
                                }
                                Function::Max => {
                                    numbers.iter().map(|(n, _)| *n).reduce(f32::max)?
                                }
                                Function::Clamp if numbers.len() == 3 => {
                                    numbers[0].0.max(numbers[1].0.min(numbers[2].0))
                                }
                                Function::Fit if numbers.len() == 1 => natural.min(numbers[0].0),
                                _ => return None,
                            };
                            if length {
                                Value::Length(number)
                            } else {
                                Value::Scalar(number)
                            }
                        }
                        _ => return None,
                    };
                    stack.push(result);
                }
            }
        }
        if stack.len() != 1 {
            return None;
        }
        let (number, length) = stack.pop()?.number()?;
        (number.is_finite() && (length || number == 0.) && (math || number >= 0.))
            .then(|| number.max(0.))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics() -> Metrics {
        Metrics {
            em: 20.,
            rem: 16.,
            ex: 10.,
            cap: 14.,
            ch: 12.,
            ic: 20.,
            lh: 30.,
            rlh: 24.,
            viewport: [1000., 800.],
        }
    }

    #[test]
    fn image_dimensions_use_css_absolute_font_viewport_and_math_units() {
        for (css, expected) in [
            ("2rem", 32.),
            ("3em", 60.),
            ("1in", 96.),
            ("50vw", 500.),
            ("calc(100% - 20px)", 380.),
            ("min(40px, 5em)", 40.),
            ("clamp(20px, 50%, 300px)", 200.),
            ("calc((2em + 3px) * 2)", 86.),
            ("var(--unknown, 2rem)", 32.),
            ("2ch", 24.),
        ] {
            assert_eq!(
                Dimension::parse(css).and_then(|dimension| dimension.resolve(
                    metrics(),
                    Some(400.),
                    80.
                )),
                Some(expected),
                "{css}"
            );
        }
    }

    #[test]
    fn invalid_css_and_unresolved_percent_heights_fall_back_to_auto() {
        for css in [
            "2wat",
            "-20px",
            "1e2",
            "calc(10px+20px)",
            "calc(1px + 2)",
            "calc(1px / 0)",
            "var(--unknown)",
        ] {
            assert_eq!(
                Dimension::parse(css).and_then(|dimension| dimension.resolve(
                    metrics(),
                    Some(400.),
                    80.
                )),
                None,
                "{css}"
            );
        }
        assert_eq!(
            Dimension::parse("50%").and_then(|dimension| dimension.resolve(metrics(), None, 80.)),
            None
        );
    }
}
