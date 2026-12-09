//! Checked pre-optimization lexical inventory for synchronous scoped tracing.
//! These are compilation-local coordinates, NOT semantic/cross-build IDs,
//! index site keys, runtime trace IDs, or evidence that a probe was retained.
use crate::ast::Type;
use crate::check::{any_in_stmts, TExpr, TProgram, TStmt, TE};
use std::cell::Cell;
use std::collections::BTreeSet;

pub const SCHEMA: &str = "atto.scoped-trace-inventory.v1";
const MAX_SITES: usize = 65_536;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopedTraceSite {
    pub function_index: u32,
    /// Zero-based pre-order among lexical diagnostic scopes in this function.
    pub site_ordinal: u32,
    /// Lexical parent, not necessarily a dynamically admitted span.
    pub parent_ordinal: Option<u32>,
}

/// A single compilation result. Consumers must independently bind the
/// exact artifact, source/config, producer and inventory digests before
/// joining with other tools. No authority or retained-site proof is implied.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ScopedTraceCompilation {
    pub artifact: Vec<u8>,
    pub sites: Vec<ScopedTraceSite>,
    /// Producer-issued scalar generic provenance, only where recorded by
    /// the actual lowerer and joined to exactly one checked function.
    /// Absence means no recorded provenance, not proof of an original site.
    pub generic_instances: Vec<CheckedGenericInstance>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CheckedGenericInstance {
    pub function_index: u32,
    pub origin: crate::scalar_generic::ScalarInstanceOrigin,
}

pub(crate) fn bind_generic_origins(
    program: &TProgram,
    origins: Vec<crate::scalar_generic::ScalarInstanceOrigin>,
) -> Result<Vec<CheckedGenericInstance>, InventoryError> {
    let mut used = BTreeSet::new();
    let mut result = Vec::with_capacity(origins.len());
    for origin in origins {
        let mut matches = program.funcs.iter().enumerate()
            .filter(|(_, f)| f.name == origin.generated_name);
        let (index, _) = matches.next().ok_or(InventoryError::InvalidScope)?;
        if matches.next().is_some() || !used.insert(index) {
            return Err(InventoryError::InvalidScope);
        }
        result.push(CheckedGenericInstance {
            function_index: u32::try_from(index).map_err(|_| InventoryError::Limit)?,
            origin,
        });
    }
    result.sort_by_key(|r| r.function_index);
    Ok(result)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InventoryError { Limit, InvalidScope }

fn walk(
    body: &[TStmt], function: u32, parent: Option<u32>,
    ordinal: &mut u32, used_tokens: &mut BTreeSet<u32>,
    sites: &mut Vec<ScopedTraceSite>,
) -> Result<(), InventoryError> {
    for stmt in body {
        match stmt {
            TStmt::Block(block) => {
                if let [
                    TStmt::Set(slot, TE { e: TExpr::TraceSpanBegin { .. }, ty: Type::Int }),
                    TStmt::Try { body, catch: None, finally: Some(cleanup), .. },
                ] = block.as_slice() {
                    if let [TStmt::Expr(TE {
                        e: TExpr::TraceSpanEnd { token }, ty: Type::Void,
                    })] = cleanup.as_slice() {
                        if slot != token || !used_tokens.insert(*token) {
                            return Err(InventoryError::InvalidScope);
                        }
                        if sites.len() >= MAX_SITES { return Err(InventoryError::Limit); }
                        let current = *ordinal;
                        *ordinal = ordinal.checked_add(1).ok_or(InventoryError::Limit)?;
                        sites.push(ScopedTraceSite {
                            function_index: function, site_ordinal: current,
                            parent_ordinal: parent,
                        });
                        walk(body, function, Some(current), ordinal, used_tokens, sites)?;
                        continue;
                    }
                }
                walk(block, function, parent, ordinal, used_tokens, sites)?;
            }
            TStmt::If(arms, otherwise) => {
                for (_, branch) in arms {
                    walk(branch, function, parent, ordinal, used_tokens, sites)?;
                }
                if let Some(branch) = otherwise {
                    walk(branch, function, parent, ordinal, used_tokens, sites)?;
                }
            }
            TStmt::Loop { body, update, .. } => {
                walk(body, function, parent, ordinal, used_tokens, sites)?;
                walk(update, function, parent, ordinal, used_tokens, sites)?;
            }
            TStmt::Try { body, catch, finally, .. } => {
                walk(body, function, parent, ordinal, used_tokens, sites)?;
                if let Some(body) = catch {
                    walk(body, function, parent, ordinal, used_tokens, sites)?;
                }
                if let Some(body) = finally {
                    walk(body, function, parent, ordinal, used_tokens, sites)?;
                }
            }
            TStmt::ForIn { body, .. } | TStmt::Defer { body, .. }
            | TStmt::Recover { body, .. } | TStmt::StateCriticalWrite(body) =>
                walk(body, function, parent, ordinal, used_tokens, sites)?,
            _ => {},
        }
    }
    Ok(())
}

pub(crate) fn inventory(program: &TProgram) -> Result<Vec<ScopedTraceSite>, InventoryError> {
    let mut sites = Vec::new();
    for (function, f) in program.funcs.iter().enumerate() {
        let function = u32::try_from(function).map_err(|_| InventoryError::Limit)?;
        let start = sites.len();
        let mut ordinal = 0;
        let mut tokens = BTreeSet::new();
        walk(&f.body, function, None, &mut ordinal, &mut tokens, &mut sites)?;
        // Independently count every typed probe, including expressions in
        // conditions/arguments. Always return false to avoid short circuiting.
        let begins = Cell::new(0usize);
        let ends = Cell::new(0usize);
        any_in_stmts(&f.body, &|e| {
            match &e.e {
                TExpr::TraceSpanBegin { .. } => begins.set(begins.get().saturating_add(1)),
                TExpr::TraceSpanEnd { .. } => ends.set(ends.get().saturating_add(1)),
                _ => {},
            }
            false
        });
        let found = sites.len() - start;
        if begins.get() != found || ends.get() != found {
            return Err(InventoryError::InvalidScope);
        }
        for token in tokens {
            if (token as usize).checked_sub(f.params.len()).and_then(|i| f.locals.get(i))
                != Some(&Type::Int) {
                return Err(InventoryError::InvalidScope);
            }
        }
    }
    Ok(sites)
}
