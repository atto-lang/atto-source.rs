//! Static pipe-template boundary witness. No typed String or provider lowering.
const MAX_TAG: usize = 64;

pub(crate) fn has_opener(source: &[char], start: usize) -> bool {
    source.get(start..).is_some_and(|tail| tail.starts_with(&['@', '|']) || tail.starts_with(&['@', '@']))
}

pub(crate) fn static_end(source: &[char], start: usize) -> Result<usize, &'static str> {
    if !has_opener(source, start) {
        return Err("E_PIPE_TEMPLATE_OPENER");
    }
    let mut at = start + 2;
    let mut tag: &[char] = &[];
    if source[start + 1] == '@' {
        let from = at;
        while let Some(&ch) = source.get(at) {
            if ch == '|' { break; }
            if !('!'..='~').contains(&ch) || ch == '\\' {
                return Err("E_PIPE_TEMPLATE_TAG_CHAR");
            }
            if at - from == MAX_TAG {
                return Err("E_PIPE_TEMPLATE_FENCE_LIMIT");
            }
            at += 1;
        }
        if at == source.len() { return Err("E_PIPE_TEMPLATE_OPENER"); }
        if at == from { return Err("E_PIPE_TEMPLATE_EMPTY_TAG"); }
        tag = &source[from..at];
        at += 1;
    }
    while let Some(&ch) = source.get(at) {
        // Compare only the bounded tag; no allocation and no unchecked cursor.
        let tail = &source[at..];
        if tail.starts_with(tag) {
            let after = tag.len();
            if tail.get(after) == Some(&'|') { return Ok(at + after + 1); }
            if !tag.is_empty() && tail.get(after..).is_some_and(|s| s.starts_with(&['\\', '|'])) {
                at += after + 2;
                continue;
            }
        }
        if ch == '\\' && tail.get(1).is_some_and(|c| matches!(*c, '\\' | '|' | '$')) {
            at += 2;
            continue;
        }
        if tail.starts_with(&['$', '{']) {
            return Err("E_PIPE_TEMPLATE_INTERPOLATION_UNSUPPORTED");
        }
        at += 1;
    }
    Err("E_PIPE_TEMPLATE_UNTERMINATED")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(input: &str, result: Result<usize, &'static str>) {
        assert_eq!(static_end(&input.chars().collect::<Vec<_>>(), 0), result, "{input:?}");
    }

    #[test]
    fn exact_close_and_escaping() {
        for (prefix, content, tag) in [
            ("@|", "a\\|b", ""),
            ("@@333|", "A || B |> f", "333"),
            ("@@<<EOF|", "\nα😀\r\n", "<<EOF"),
            ("@@aa|", "a", "aa"),
            ("@@EOF|", "EOF\\|", "EOF"),
            ("@@${|", "${\\|", "${"),
            ("@@{|", "\\$", "{"),
        ] {
            let literal = format!("{prefix}{content}{tag}|");
            check(&format!("{literal};tail"), Ok(literal.chars().count()));
        }
        let tag = "x".repeat(64);
        let literal = format!("@@{tag}|x{tag}|");
        check(&literal, Ok(literal.chars().count()));
    }

    #[test]
    fn rejects_malformed_and_dynamic_without_token_publication() {
        for (input, code) in [
            ("@@|x|", "E_PIPE_TEMPLATE_EMPTY_TAG"),
            ("@@bad tag|", "E_PIPE_TEMPLATE_TAG_CHAR"),
            ("@@é|", "E_PIPE_TEMPLATE_TAG_CHAR"),
            ("@@x\\y|", "E_PIPE_TEMPLATE_TAG_CHAR"),
            ("@@EOF", "E_PIPE_TEMPLATE_OPENER"),
            ("@@EOF|eof|", "E_PIPE_TEMPLATE_UNTERMINATED"),
            ("@|x\\", "E_PIPE_TEMPLATE_UNTERMINATED"),
            ("@@SQL|SELECT ${id}SQL|", "E_PIPE_TEMPLATE_INTERPOLATION_UNSUPPORTED"),
        ] {
            check(input, Err(code));
        }
        check(&format!("@@{}|x|", "a".repeat(65)), Err("E_PIPE_TEMPLATE_FENCE_LIMIT"));
        for source in ["@Doc", "@333|", "@#|"] {
            assert!(!has_opener(&source.chars().collect::<Vec<_>>(), 0));
        }
    }

    #[test]
    fn bounded_exhaustive_encoded_payload_boundaries() {
        fn visit(value: &mut String, depth: usize, checked: &mut usize) {
            let encoded = value.replace('\\', "\\\\").replace('|', "\\|").replace('$', "\\$");
            for tag in ["", "a", "aa", "333", "<<EOF", "###", "${", "{", "@", "\"", "$", "a$a"] {
                let prefix = if tag.is_empty() { "@|".to_owned() } else { format!("@@{tag}|") };
                let literal = format!("{prefix}{encoded}{tag}|");
                check(&format!("{literal};tail"), Ok(literal.chars().count()));
                *checked += 1;
            }
            if depth == 0 { return; }
            for ch in ['a', '|', '#', '\\', '$', '{', '}', '"', '\'', '`', '\n'] {
                value.push(ch);
                visit(value, depth - 1, checked);
                value.pop();
            }
        }
        let mut checked = 0;
        visit(&mut String::new(), 4, &mut checked);
        assert_eq!(checked, 193260);
    }
}
