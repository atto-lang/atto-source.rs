//! Typed context schema and binding plan shared by the bounded scalar frontends.
//! This is an admission/dispatch plan before ordinary AST type checking,
//! not yet a first-class runtime value. No capability can enter this profile.
use crate::ast::Type;

#[derive(Debug)]
pub(super) struct ContextSchema<'a> {
    owner: &'a str,
    member: &'a str,
    fields: Vec<(Type, &'a str)>,
}
impl<'a> ContextSchema<'a> {
    pub(super) fn new(owner: &'a str, member: &'a str, fields: Vec<(Type, &'a str)>) -> Result<Self, &'static str> {
        if owner == member || fields.is_empty() || fields.len() > 8 ||
            fields.iter().enumerate().any(|(i, (ty, name))|
                !matches!(ty, Type::Int | Type::Bool) || *name == owner ||
                fields[..i].iter().any(|(_, prior)| prior == name)) {
            return Err("invalid scalar context schema");
        }
        Ok(Self { owner, member, fields })
    }
    pub(super) fn field(&self, i: usize) -> (Type, &'a str) { self.fields[i] }
    pub(super) fn len(&self) -> usize { self.fields.len() }
    pub(super) fn bind<T>(&self, actuals: Vec<(Option<&str>, T)>) -> Result<BindContext<T>, &'static str> {
        if actuals.len() != self.len() { return Err("context arity mismatch"); }
        let named = actuals.iter().any(|(key, _)| key.is_some());
        let mut seen = [false; 8];
        let mut entries = Vec::with_capacity(actuals.len());
        for (lexical, (key, value)) in actuals.into_iter().enumerate() {
            let slot = match key {
                Some(name) => self.fields.iter().position(|(_, n)| *n == name)
                    .ok_or("unknown named context key")?,
                None if named => return Err("mixed named and positional context"),
                None => lexical,
            };
            if seen[slot] { return Err("duplicate named context key"); }
            seen[slot] = true;
            entries.push((slot, self.fields[slot].0, value));
        }
        Ok(BindContext { named, entries })
    }
    pub(super) fn invoke(&self, owner: &str, member: &str) -> Result<(), &'static str> {
        if owner != self.owner || member != self.member { return Err("unknown contextual owner or member"); }
        Ok(())
    }
}

/// Entries are ALWAYS in source evaluation order. The index denotes the
/// canonical field destination, not a permutation of expression evaluation.
#[derive(Debug)]
pub(super) struct BindContext<T> {
    named: bool,
    entries: Vec<(usize, Type, T)>,
}
impl<T> BindContext<T> {
    pub(super) fn is_named(&self) -> bool { self.named }
    pub(super) fn into_entries(self) -> Vec<(usize, Type, T)> { self.entries }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_schema_permutations_preserve_source_order() {
        fn permutations(schema: &ContextSchema<'_>, order: &mut Vec<usize>, count: &mut usize) {
            if order.len() == schema.len() {
                let plan = schema.bind(order.iter().enumerate().map(|(lex, &slot)|
                    (Some(schema.field(slot).1), lex)).collect()).unwrap();
                assert!(plan.is_named());
                for (lex, (slot, ty, value)) in plan.into_entries().into_iter().enumerate() {
                    assert_eq!(slot, order[lex]);
                    assert_eq!(ty, schema.field(slot).0);
                    assert_eq!(value, lex);
                }
                *count += 1;
                return;
            }
            for i in 0..schema.len() {
                if !order.contains(&i) {
                    order.push(i); permutations(schema, order, count); order.pop();
                }
            }
        }
        let names = ["a","b","c","d","e","f","g","h"];
        let mut count=0;
        for n in 1..=8 {
            let schema=ContextSchema::new("Scale","apply",names[..n].iter().enumerate().map(|(i,&name)|
                (if i%2==0 {Type::Int} else {Type::Bool},name)).collect()).unwrap();
            permutations(&schema,&mut Vec::new(),&mut count);
        }
        assert_eq!(count,46233);
    }
    #[test]
    fn denies_wrong_authority_and_shape() {
        assert!(ContextSchema::new("Scale","Scale",vec![(Type::Int,"x")]).is_err());
        assert!(ContextSchema::new("Scale","apply",vec![(Type::Class(0),"x")]).is_err());
        let s=ContextSchema::new("Scale","apply",vec![(Type::Int,"x"),(Type::Bool,"y")]).unwrap();
        assert!(s.bind(vec![(Some("x"),0),(Some("x"),1)]).is_err());
        assert!(s.bind(vec![(Some("z"),0),(Some("y"),1)]).is_err());
        assert!(s.bind(vec![(None,0),(Some("y"),1)]).is_err());
        assert!(s.bind(vec![(None,0)]).is_err());
        assert!(s.invoke("Other","apply").is_err());
        assert!(s.invoke("Scale","other").is_err());
        assert!(s.invoke("Scale","apply").is_ok());
        let b=s.bind(vec![(None,1),(None,2)]).unwrap();
        assert!(!b.is_named());
        assert_eq!(b.into_entries(),vec![(0,Type::Int,1),(1,Type::Bool,2)]);
    }
}
