//! Parse-only I/O direction shorthand preflight for the restricted browser compiler.
//! Retains the existing lexer representation of nested generic '>>' as two Gt
//! tokens. This is NOT typechecking, channel/stream I/O, or select lowering.

use crate::diag::{Diagnostic, Pos};
use crate::lexer::{Tok, Token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction { Read, Write }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context { Standalone, SelectArm }

/// Explicit execution mode. Direct operations may statically require suspends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { Direct, Nonblocking, TryImmediate, Detached }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IoShorthand {
    pub direction: Direction,
    pub context: Context,
    pub mode: Mode,
    pub source_or_sink: String,
    pub binder: Option<String>,
    /// Qualified RHS of one checked write: never a hidden stream pump.
    /// The guest must reject known stream handles (e.g. stdio.in) as values.
    pub readable_rhs_candidate: Option<String>,
    /// True for reversed read-binding syntax with the binder on the left.
    pub read_binder_on_left: bool,
    /// Operator start position. Payload is intentionally not evaluated.
    pub pos: Pos,
}

fn word(tok: &Token) -> Option<&str> {
    match &tok.tok { Tok::Ident(s) => Some(s), _ => None }
}

fn op_at(tokens: &[Token], i: usize) -> Option<Direction> {
    let (a, b) = (tokens.get(i)?, tokens.get(i + 1)?);
    if a.pos.line != b.pos.line || a.pos.col.checked_add(1) != Some(b.pos.col) {
        return None;
    }
    // Three contiguous angle brackets are integer shifts, NEVER stream I/O.
    // Examine both sides so neither overlapping pair is misclassified.
    let embedded_in_triple = |kind: &Tok| {
        (i > 0 && tokens[i - 1].tok == *kind
            && tokens[i - 1].pos.line == a.pos.line
            && tokens[i - 1].pos.col.checked_add(1) == Some(a.pos.col))
        || tokens.get(i + 2).is_some_and(|next| next.tok == *kind
            && next.pos.line == b.pos.line
            && b.pos.col.checked_add(1) == Some(next.pos.col))
    };
    match (&a.tok, &b.tok) {
        (Tok::Lt, Tok::Lt) if !embedded_in_triple(&Tok::Lt) => Some(Direction::Write),
        (Tok::Gt, Tok::Gt) if !embedded_in_triple(&Tok::Gt) => Some(Direction::Read),
        _ => None,
    }
}

fn path(tokens: &[Token], start: usize, end: usize) -> Option<String> {
    if start >= end { return None; }
    // Parenthesized, side-effect-free path receivers are valid in v1.
    // Complex computed expressions need the real AST parser/typechecker.
    let (start, end) = if matches!(&tokens[start].tok, Tok::LParen)
        && matches!(&tokens[end - 1].tok, Tok::RParen)
    {
        (start + 1, end - 1)
    } else {
        (start, end)
    };
    if start >= end { return None; }
    let mut components = Vec::new();
    let mut i = start;
    while i < end {
        components.push(word(&tokens[i])?.to_owned());
        i += 1;
        if i == end { break; }
        if !matches!(&tokens[i].tok, Tok::Dot) { return None; }
        i += 1;
        if i == end { return None; }
    }
    Some(components.join("."))
}

/// Restricted syntax candidate only: prefix bang followed by a qualified
/// value path. Computed operands require the real expression parser.
fn explicit_owned_path(tokens: &[Token], start: usize, end: usize) -> bool {
    let Some(verb) = tokens.get(start).and_then(word) else { return false; };
    if !matches!(verb, "copy" | "take" | "share" | "borrow") {
        return false;
    }
    let Some(first) = tokens.get(start + 1) else { return false; };
    if first.tok != Tok::Bang
        || start + 1 >= end
        || tokens[start].pos.line != first.pos.line
        || tokens[start].pos.col.checked_add(verb.len() as u32) != Some(first.pos.col)
    {
        return false;
    }
    let mut cursor = start + 2;
    if verb == "copy" && cursor < end && tokens[cursor].tok == Tok::Bang {
        if first.pos.line != tokens[cursor].pos.line
            || first.pos.col.checked_add(1) != Some(tokens[cursor].pos.col)
        {
            return false;
        }
        cursor += 1;
    }
    if cursor >= end {
        return false;
    }
    let bang = &tokens[cursor - 1];
    if bang.pos.line == tokens[cursor].pos.line
        && bang.pos.col.checked_add(1) == Some(tokens[cursor].pos.col)
    {
        return false;
    }
    if verb == "borrow" && word(&tokens[cursor]) == Some("mut") {
        cursor += 1;
    }
    path(tokens, cursor, end).is_some()
}

/// A `when` I/O guard belongs to the immediately enclosing select body.
/// Merely seeing the word `when` at a statement boundary must never grant
/// select-only atomicity or alter the parse of ordinary blocks.
fn select_body_for_when(tokens: &[Token], when_start: usize) -> bool {
    let mut braces = Vec::new();
    for (i, token) in tokens.iter().enumerate().take(when_start) {
        match &token.tok {
            Tok::LBrace => braces.push(i),
            Tok::RBrace => { braces.pop(); }
            _ => {}
        }
    }
    let Some(&open) = braces.last() else { return false; };
    if open == 0 { return false; }
    // Direct `select {` and typed `select<Type<...>> {` both own
    // the immediately enclosed guards. Other blocks cannot inherit the
    // permission merely by nesting somewhere inside a select statement.
    if word(&tokens[open - 1]) == Some("select") { return true; }
    if !matches!(&tokens[open - 1].tok, Tok::Gt) { return false; }
    let mut depth = 0usize;
    for j in (0..open).rev() {
        match &tokens[j].tok {
            Tok::Gt => depth += 1,
            Tok::Lt => {
                if depth == 0 { return false; }
                depth -= 1;
                if depth == 0 {
                    return j > 0 && word(&tokens[j - 1]) == Some("select");
                }
            }
            _ => {}
        }
    }
    false
}

fn syntax(pos: Pos, message: &str) -> Diagnostic {
    Diagnostic::new(pos, "E_IO_SYNTAX", message)
}

fn end_at(tokens: &[Token], start: usize, context: Context) -> Option<usize> {
    let mut parens = 0u16;
    let mut brackets = 0u16;
    for (i, token) in tokens.iter().enumerate().skip(start) {
        match &token.tok {
            Tok::LParen => parens = parens.checked_add(1)?,
            Tok::RParen => parens = parens.checked_sub(1)?,
            Tok::LBracket => brackets = brackets.checked_add(1)?,
            Tok::RBracket => brackets = brackets.checked_sub(1)?,
            Tok::Semi if parens == 0 && brackets == 0 && context == Context::Standalone => return Some(i),
            Tok::Arrow if parens == 0 && brackets == 0 && context == Context::SelectArm => return Some(i),
            Tok::Eof | Tok::RBrace if parens == 0 && brackets == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Parse the entire optional type annotation, never just its first token.
/// The preflight intentionally supports only path types with nested generic
/// arguments. Unsupported richer type grammars must be implemented in the
/// real parser instead of silently accepting unchecked trailing tokens.
fn type_ref(tokens: &[Token], cursor: &mut usize, end: usize, depth: usize) -> bool {
    if depth > 64 || *cursor >= end || word(&tokens[*cursor]).is_none() {
        return false;
    }
    *cursor += 1;
    while *cursor + 1 < end
        && matches!(&tokens[*cursor].tok, Tok::Dot | Tok::ColonColon)
    {
        if word(&tokens[*cursor + 1]).is_none() { return false; }
        *cursor += 2;
    }
    if *cursor < end && matches!(&tokens[*cursor].tok, Tok::Lt) {
        *cursor += 1;
        if !type_ref(tokens, cursor, end, depth + 1) { return false; }
        while *cursor < end && matches!(&tokens[*cursor].tok, Tok::Comma) {
            *cursor += 1;
            if !type_ref(tokens, cursor, end, depth + 1) { return false; }
        }
        if *cursor >= end || !matches!(&tokens[*cursor].tok, Tok::Gt) { return false; }
        *cursor += 1;
    }
    true
}

fn valid_read_annotation(tokens: &[Token], start: usize, end: usize) -> bool {
    if start >= end || !matches!(&tokens[start].tok, Tok::Colon) { return false; }
    let mut cursor = start + 1;
    type_ref(tokens, &mut cursor, end, 0) && cursor == end
}

/// Read binding syntax is a declaration, never an assignment.
/// Compile-time const cannot be initialized by effectful I/O.
fn read_binder(tokens: &[Token], start: usize, end: usize, pos: Pos) -> Result<String, Diagnostic> {
    let qualifier = tokens.get(start).and_then(word);
    if qualifier == Some("const") {
        return Err(Diagnostic::new(pos, "E_CONST_EFFECT",
            "const requires a compile-time initializer; use val or let for runtime I/O reads"));
    }
    if !matches!(qualifier, Some("val" | "let")) {
        return Err(syntax(pos, "read shorthand requires val or let followed by a binding name"));
    }
    let name = tokens.get(start + 1).and_then(word)
        .filter(|w| *w != "when" && !crate::parser::is_reserved(w))
        .ok_or_else(|| syntax(pos, "read shorthand requires a binding name"))?;
    if start + 2 != end && !valid_read_annotation(tokens, start + 2, end) {
        return Err(syntax(pos, "read shorthand requires a complete ': Type' annotation (no trailing tokens)"));
    }
    Ok(name.to_owned())
}

/// Bounded syntax preflight. Recognition is distinct from capability typing,
/// suspension-effect verification and guest execution. Unimplemented forms
/// are subsequently rejected by the browser compiler before guest emission.
pub fn inspect(tokens: &[Token]) -> Result<Vec<IoShorthand>, Diagnostic> {
    inspect_inner(tokens, false)
}

/// The compiler may defer explicit int declaration syntax with a computed
/// RHS to the checked scalar parser. Path-shaped channel reads still go
/// through the existing I/O preflight, including its effect diagnostics.
pub(crate) fn inspect_for_compiler(tokens: &[Token]) -> Result<Vec<IoShorthand>, Diagnostic> {
    inspect_inner(tokens, true)
}

fn inspect_inner(tokens: &[Token], scalar_declarations: bool) -> Result<Vec<IoShorthand>, Diagnostic> {
    let mut found = Vec::new();
    for i in 0..tokens.len().saturating_sub(1) {
        let Some(operator) = op_at(tokens, i) else { continue; };
        // Locate the beginning of the containing statement or select arm.
        // This deliberately does not reinterpret embedded numeric operators.
        let mut start = i;
        while start > 0 && !matches!(&tokens[start - 1].tok,
            Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::Arrow)
        {
            start -= 1;
        }
        let is_when = tokens.get(start).and_then(word) == Some("when");
        let context = if is_when {
            if !select_body_for_when(tokens, start) {
                return Err(syntax(tokens[start].pos,
                    "I/O 'when' guards are only valid directly inside select blocks"));
            }
            Context::SelectArm
        } else {
            Context::Standalone
        };
        let after_when = start + usize::from(is_when);
        let mode = match tokens.get(after_when).and_then(word) {
            Some("nb") => Mode::Nonblocking,
            Some("try") => Mode::TryImmediate,
            Some("do") => Mode::Detached,
            _ => Mode::Direct,
        };
        if context == Context::SelectArm && mode != Mode::Direct {
            return Err(syntax(tokens[after_when].pos,
                "nb/try cannot prefix a select arm; use do nb select or ordinary when I/O"));
        }
        let lhs_start = after_when + usize::from(mode != Mode::Direct);
        let op_pos = tokens[i].pos;
        let rhs_start = i + 2;
        // Explicit readch and writech are complete operations; combining them
        // with another direction guard is malformed, not an implicit cast.
        if matches!(tokens.get(lhs_start).and_then(word), Some("readch" | "writech")) {
            return Err(syntax(op_pos,
                "do not append << or >> to readch/writech; bind the returned value or Future with val/let"));
        }
        // A declaration with an initializer is NOT a reverse read binding.
        // In particular, const x: int = 1 << 3 remains an ordinary expression
        // and must not be mistaken for an effectful const I/O read.
        let has_assignment = tokens[lhs_start..i].iter()
            .any(|token| matches!(token.tok, Tok::Assign));
        let reversed_read = operator == Direction::Write && !has_assignment
            && matches!(tokens.get(lhs_start).and_then(word), Some("const" | "val" | "let"));
        if reversed_read && mode == Mode::Detached {
            return Err(Diagnostic::new(op_pos, "E_IO_DISCARD",
                "detached read cannot bind to caller-local storage; use do readch channel, |outcome| -> void { ... }"));
        }
        if reversed_read && mode != Mode::Direct {
            return Err(syntax(op_pos,
                "nonblocking/immediate reversed read is not in v1; use nb/try source >> val binding"));
        }
        // Ownership-qualified value-first writes are not read bindings or
        // continuous pipes. Recognize this restricted path-shaped candidate,
        // but refuse guest emission until typed endpoint and escrow lowering
        // are implemented. Never infer ownership from token spelling alone.
        if operator == Direction::Read
            && explicit_owned_path(tokens, lhs_start, i)
            && end_at(tokens, rhs_start, context)
                .and_then(|end| path(tokens, rhs_start, end))
                .is_some()
        {
            return Err(Diagnostic::new(op_pos, "E_UNSUPPORTED",
                "value-first ownership-qualified channel write requires typed ownership and endpoint lowering"));
        }
        let lhs_path = if reversed_read { None } else { path(tokens, lhs_start, i) };
        if !reversed_read && lhs_path.is_none() { continue; }
        let end = end_at(tokens, rhs_start, context)
            .ok_or_else(|| syntax(op_pos, "I/O shorthand requires ';' or '->' after its operand"))?;
        if end == rhs_start {
            return Err(syntax(op_pos, "I/O shorthand requires a value or binding"));
        }
        if mode == Mode::Detached && (operator == Direction::Read || reversed_read) {
            return Err(Diagnostic::new(op_pos, "E_IO_DISCARD",
                "detached read cannot bind to the caller; use do readch channel, |outcome| -> void { ... }"));
        }
        if scalar_declarations && reversed_read && context == Context::Standalone
            && mode == Mode::Direct && i == lhs_start + 3
            && tokens.get(lhs_start + 1).and_then(word) == Some("int")
            && tokens.get(lhs_start + 2).and_then(word)
                .is_some_and(|name| !crate::parser::is_reserved(name))
            && path(tokens, rhs_start, end).is_none()
        {
            // This is only a syntax handoff, not a capability or type grant.
            // The parser inserts a checked int ascription and normal binding.
            continue;
        }
        let (direction, subject, binder, readable_rhs_candidate) = if reversed_read {
            let binding = read_binder(tokens, lhs_start, i, op_pos)?;
            let source = path(tokens, rhs_start, end)
                .ok_or_else(|| syntax(op_pos,
                    "reversed read requires a qualified readable source; computed expressions are not yet supported"))?;
            (Direction::Read, source, Some(binding), None)
        } else if operator == Direction::Read {
            if matches!(tokens.get(rhs_start).and_then(word), Some("val" | "let" | "const")) {
                let binding = read_binder(tokens, rhs_start, end, op_pos)?;
                (Direction::Read, lhs_path.unwrap(), Some(binding), None)
            } else {
                // '>>' is always ONE read to a fresh val/let binder.
                // Continuous connections use the 'pipe' keyword, not
                // a bare source >> sink or an existing-local assignment.
                return Err(syntax(op_pos,
                    "read shorthand requires val/let binder; use 'pipe' for a continuous connection"));
            }
        } else {
            for j in rhs_start..end {
                if op_at(tokens, j).is_some() {
                    return Err(syntax(op_pos, "chained I/O direction operators are not allowed in v1"));
                }
            }
            // Exactly one write. A readable endpoint must not be promoted
            // to an implicit continuous pump by the capability checker.
            let candidate = path(tokens, rhs_start, end);
            (Direction::Write, lhs_path.unwrap(), None, candidate)
        };
        found.push(IoShorthand {
            direction, context, mode, source_or_sink: subject, binder,
            readable_rhs_candidate,
            read_binder_on_left: reversed_read, pos: op_pos,
        });
    }
    Ok(found)
}


/// Parse-only continuous connection. The complete typed and cancellable
/// guest runtime is not available in the browser compiler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipeCandidate {
    pub source: String,
    pub sink: String,
    pub pos: Pos,
}

/// A pure endpoint path or capture-free actor spawn candidate. This is
/// syntactic recognition only; typechecking must prove send/receive or
/// readable/writable contracts before the runtime may execute a pipe.
fn pipe_endpoint(tokens: &[Token], start: usize, end: usize) -> Option<String> {
    if let Some(v) = path(tokens, start, end) { return Some(v); }
    if end == start + 4
        && word(&tokens[start]) == Some("spawn")
        && matches!(&tokens[start+1].tok, Tok::Ident(_))
        && matches!(&tokens[start+2].tok, Tok::LParen)
        && matches!(&tokens[start+3].tok, Tok::RParen) {
        return Some(format!("spawn {}()", word(&tokens[start+1])?));
    }
    None
}

/// The single keyword 'pipe' connects producer -> consumer. Unlike '>>'
/// and '<<', it is not a one-shot value operation. The browser subset
/// recognizes exactly one pair, then fails closed before Wasm emission.
pub fn inspect_pipe(tokens: &[Token]) -> Result<Vec<PipeCandidate>, Diagnostic> {
    let mut out = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        if word(t) != Some("pipe") { continue; }
        let mut start = i;
        while start > 0 && !matches!(&tokens[start-1].tok,
            Tok::Semi | Tok::LBrace | Tok::RBrace | Tok::Arrow) {
            start -= 1;
        }
        let pos = t.pos;
        if matches!(tokens.get(start).and_then(word),
            Some("nb" | "try" | "do" | "when" | "return")) {
            return Err(syntax(pos,
                "continuous 'pipe' cannot be detached, used as a select guard, or returned implicitly"));
        }
        let end = end_at(tokens, i+1, Context::Standalone).ok_or_else(|| syntax(pos,
            "continuous 'pipe' requires a complete standalone ';'-terminated statement"))?;
        if tokens[i+1..end].iter().any(|token| word(token) == Some("pipe")) {
            return Err(syntax(pos,
                "chained continuous pipes require a separately checked actor/stream graph"));
        }
        let source = pipe_endpoint(tokens,start,i).ok_or_else(||syntax(pos,
            "left pipe endpoint must be a qualified readable/channel path or spawn Actor()"));
        let sink = pipe_endpoint(tokens,i+1,end).ok_or_else(||syntax(pos,
            "right pipe endpoint must be a qualified writable/channel path or spawn Actor()"));
        out.push(PipeCandidate { source: source?, sink: sink?, pos });
    }
    Ok(out)
}
