//! Compile-time scalar display record; no runtime guest allocation or ABI change.
pub(crate) const MAX_ARGUMENTS: usize = 32;

#[derive(Clone, Copy, Debug)]
pub(crate) enum Mode { Print, Println, Log }

#[derive(Clone, Copy, Debug)]
pub(crate) enum Literal<'a> { Text(&'a str), Int(i64), Bool(bool) }

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Error { Arity, Bytes }

pub(crate) fn format_record(mode: Mode, values: &[Literal<'_>], limit: usize) -> Result<String, Error> {
    if values.len() > MAX_ARGUMENTS { return Err(Error::Arity); }
    let mut output = String::new();
    fn append(output: &mut String, part: &str, limit: usize) -> Result<(), Error> {
        if part.len() > limit.saturating_sub(output.len()) { return Err(Error::Bytes); }
        output.push_str(part);
        Ok(())
    }
    for (i, value) in values.iter().enumerate() {
        if i != 0 && matches!(mode, Mode::Log) { append(&mut output, " ", limit)?; }
        match value {
            Literal::Text(s) => append(&mut output, s, limit)?,
            Literal::Int(n) => append(&mut output, &n.to_string(), limit)?,
            Literal::Bool(b) => append(&mut output, if *b { "true" } else { "false" }, limit)?,
        }
    }
    if !matches!(mode, Mode::Print) { append(&mut output, "\n", limit)?; }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exhaustive_scalar_records() {
        let alphabet = ["", "a", "é", "😀", "\0", "\n", " ", "true"];
        let mut count = 0;
        for n in 0..=4u32 {
            for mut code in 0..alphabet.len().pow(n) {
                let mut parts = Vec::new();
                for _ in 0..n { parts.push(alphabet[code % alphabet.len()]); code /= alphabet.len(); }
                let values: Vec<_> = parts.iter().map(|s| Literal::Text(s)).collect();
                for (mode, sep, end) in [(Mode::Print, "", ""), (Mode::Println, "", "\n"), (Mode::Log, " ", "\n")] {
                    let expected = parts.join(sep) + end;
                    assert_eq!(format_record(mode, &values, expected.len()), Ok(expected.clone()));
                    if !expected.is_empty() {
                        assert_eq!(format_record(mode, &values, expected.len()-1), Err(Error::Bytes));
                    }
                    count += 1;
                }
            }
        }
        assert_eq!(count, 14043);
        println!("{count} exhaustive formatting cases");
    }
    #[test]
    fn typed_and_boundary_records() {
        assert_eq!(format_record(Mode::Log, &[Literal::Int(i64::MIN), Literal::Bool(false), Literal::Text(""), Literal::Int(i64::MAX)], 128).unwrap(), "-9223372036854775808 false  9223372036854775807\n");
        assert_eq!(format_record(Mode::Log, &[Literal::Text(""); 32], 32).unwrap(), " ".repeat(31)+"\n");
        assert_eq!(format_record(Mode::Print, &[Literal::Text(""); 33], 0), Err(Error::Arity));
        assert_eq!(format_record(Mode::Log, &[], 0), Err(Error::Bytes));
        assert_eq!(format_record(Mode::Print, &[], 0), Ok(String::new()));
    }
}
