//! Opt-in native AOT qualification subset. The browser ABI has no cooperative
//! write import. Never silently substitute its unacknowledged print operation.
//! Accept one closed, zero-argument main with literal writes and an optional checked
//! immediate binding returned to the embedding host. No user formatting,
//! imports, overloads or shadowable endpoint names in this profile.
use crate::diag::Diagnostic;
use crate::lexer::{lex, Tok, Token};
use crate::runtime_parking_effects::{
    check_immediate_sites, infer_parking, CallableParking, ImmediateSite, ParkingEffects,
};
use std::fmt::Write;

pub struct NativeOutput {
    pub rust: String,
    pub effects: ParkingEffects,
}

struct Parser {
    tokens: Vec<Token>,
    i: usize,
}
impl Parser {
    fn token(&self) -> &Token {
        &self.tokens[self.i]
    }
    fn error(&self, code: &'static str) -> Diagnostic {
        Diagnostic::new(
            self.token().pos,
            code,
            "expected a checked literal output program",
        )
    }
    fn eat(&mut self, t: Tok) -> Result<(), Diagnostic> {
        if self.token().tok != t {
            return Err(self.error("E_OUTPUT_SYNTAX"));
        }
        self.i += 1;
        Ok(())
    }
    fn is(&self, s: &str) -> bool {
        matches!(&self.token().tok,Tok::Ident(x) if x==s)
    }
    fn word(&mut self, s: &str) -> Result<(), Diagnostic> {
        self.eat(Tok::Ident(s.into()))
    }
}

enum Record {
    Ordinary(String),
    Immediate(String),
    Discard(String),
}

pub fn compile(source: &str) -> Result<NativeOutput, Diagnostic> {
    if source.len() > 65536 {
        return Err(Diagnostic::new(
            Default::default(),
            "E_OUTPUT_LIMIT",
            "source exceeds 64 KiB",
        ));
    }
    let mut p = Parser {
        tokens: lex(source)?,
        i: 0,
    };
    p.word("pub")?;
    p.word("fnc")?;
    p.word("main")?;
    p.eat(Tok::LParen)?;
    p.eat(Tok::RParen)?;
    if p.token().tok == Tok::Arrow {
        p.eat(Tok::Arrow)?;
    } else {
        p.eat(Tok::Colon)?;
    }
    let void = p.is("void");
    if void {
        p.word("void")?;
    } else {
        p.word("Result")?;
        p.eat(Tok::Lt)?;
        p.word("ImmediateWrite")?;
        p.eat(Tok::Comma)?;
        p.word("IoError")?;
        p.eat(Tok::Gt)?;
    }
    p.eat(Tok::LBrace)?;
    let mut ops = Vec::new();
    let mut bind = None;
    let mut graph = vec![CallableParking {
        direct: ParkingEffects::default(),
        calls: vec![],
    }];
    while !p.is("return") && p.token().tok != Tok::RBrace {
        if ops.len() >= 256 {
            return Err(p.error("E_OUTPUT_LIMIT"));
        }
        let capture = p.is("let");
        let immediate = capture || p.is("nb");
        if capture {
            if void || bind.is_some() {
                return Err(p.error("E_UNCHECKED_ADMISSION"));
            }
            p.word("let")?;
            let Tok::Ident(name) = &p.token().tok else {
                return Err(p.error("E_OUTPUT_BINDING"));
            };
            if matches!(
                name.as_str(),
                "_" | "stdio" | "nb" | "return" | "let" | "main" | "fnc" | "pub" | "true" | "false"
            ) {
                return Err(p.error("E_OUTPUT_BINDING"));
            }
            bind = Some(name.clone());
            p.i += 1;
            p.eat(Tok::Assign)?;
        }
        if immediate {
            p.word("nb")?;
            if !p.is("stdio") {
                return Err(p.error("E_NONBLOCKING_VARIANT_UNAVAILABLE"));
            }
        }
        p.word("stdio")?;
        p.eat(Tok::Dot)?;
        let line = p.is("println");
        if !line && !p.is("print") {
            return Err(p.error("E_OUTPUT_TARGET"));
        }
        p.i += 1;
        p.eat(Tok::LParen)?;
        let mut text = match &p.token().tok {
            Tok::Str(s) => {
                let t = s.clone();
                p.i += 1;
                t
            }
            Tok::RParen if line => String::new(),
            _ if immediate => return Err(p.error("E_NONBLOCKING_EXPRESSION_UNRESOLVED")),
            _ => return Err(p.error("E_OUTPUT_LITERAL")),
        };
        p.eat(Tok::RParen)?;
        p.eat(Tok::Semi)?;
        if line {
            text.push('\n');
        }
        let root = graph.len();
        graph[0].calls.push(Some(root));
        graph.push(CallableParking {
            direct: ParkingEffects {
                runtime_park: !immediate,
                ..Default::default()
            },
            calls: vec![],
        });
        ops.push(if capture {
            Record::Immediate(text)
        } else if immediate {
            Record::Discard(text)
        } else {
            Record::Ordinary(text)
        });
    }
    if void {
        if p.is("return") {
            p.word("return")?;
            p.eat(Tok::Semi)?;
        }
    } else {
        p.word("return")?;
        let name = bind.ok_or_else(|| p.error("E_UNCHECKED_ADMISSION"))?;
        if !p.is(&name) {
            return Err(p.error("E_UNCHECKED_ADMISSION"));
        }
        p.i += 1;
        p.eat(Tok::Semi)?;
    }
    p.eat(Tok::RBrace)?;
    if p.token().tok != Tok::Eof {
        return Err(p.error("E_OUTPUT_TRAILING"));
    }
    let sites: Vec<_> = ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Record::Immediate(_) | Record::Discard(_) => Some(ImmediateSite {
                root: i + 1,
                has_immediate_variant: true,
            }),
            _ => None,
        })
        .collect();
    // All leaves are known literal operations on the serialized owner lane.
    let checks = check_immediate_sites(&graph, &vec![Some(false); graph.len()], &sites)
        .map_err(|e| p.error(e))?;
    for c in checks {
        c.map_err(|e| p.error(e))?;
    }
    let effects = infer_parking(&graph).map_err(|e| p.error(e))?[0];

    // Emit direct Rust calls and let rustc lower the async body to a stackless
    // frame. Only ordinary writes introduce await points. The checked result
    // stays live across later parking and is returned even for WouldBlock.
    let prefix = if effects.runtime_park { "async " } else { "" };
    // A void body with ordinary writes still needs the host's error ABI.
    let signature = match (void, effects.runtime_park) {
        (true, false) => "",
        (true, true) => " -> Result<(), Error>",
        (false, _) => " -> Result<ImmediateWrite, Error>",
    };
    let mut rust = format!("pub {prefix}fn guest(io: &Output){signature} {{\n");
    for op in ops {
        match op {
            Record::Ordinary(s) => writeln!(rust, "    io.write({s:?}).await?;").unwrap(),
            Record::Discard(s) => writeln!(rust, "    io.write_discard({s:?});").unwrap(),
            Record::Immediate(s) => {
                writeln!(rust, "    let admission = io.try_write({s:?});").unwrap()
            }
        }
    }
    if !void {
        rust.push_str("    admission\n");
    } else if effects.runtime_park {
        rust.push_str("    Ok(())\n");
    }
    rust.push_str("}\n");
    Ok(NativeOutput { rust, effects })
}
