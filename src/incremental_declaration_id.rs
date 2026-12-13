//! Experimental canonical incremental declaration identity v1.
//! Resolver supplies canonical package instance and overload discriminators.
//! This is host compiler metadata, not cache authorization or guest ABI.

const DOMAIN: &[u8] = b"atto.incremental.decl-id.v1\0";
const MAX: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeclId<'a> {
    pub package_instance: &'a str,
    pub scope_kind: &'a str,
    pub scope: &'a str,
    pub enclosing: &'a [&'a str],
    pub kind: &'a str,
    pub name: &'a str,
    pub overload: &'a [&'a str],
}

fn text(s: &str, max: usize) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > max || s.bytes().any(|b| b < 32 || b == 127) {
        return Err("invalid identity component");
    }
    Ok(())
}
fn push(out: &mut Vec<u8>, bytes: &[u8]) -> Result<(), &'static str> {
    if bytes.len() > MAX - out.len() { return Err("identity exceeds bound"); }
    out.extend_from_slice(bytes);
    Ok(())
}
fn count(out: &mut Vec<u8>, n: usize) -> Result<(), &'static str> {
    push(out, &(n as u32).to_be_bytes())
}
fn field(out: &mut Vec<u8>, s: &str) -> Result<(), &'static str> {
    text(s, 4096)?;
    count(out, s.len())?;
    push(out, s.as_bytes())
}
fn sequence(out: &mut Vec<u8>, items: &[&str]) -> Result<(), &'static str> {
    if items.len() > 128 { return Err("identity sequence exceeds bound"); }
    count(out, items.len())?;
    for s in items { field(out, s)?; }
    Ok(())
}
fn namespace(s: &str) -> bool {
    s.split('.').all(|part| {
        let mut bytes = part.bytes();
        matches!(bytes.next(), Some(b'A'..=b'Z' | b'a'..=b'z' | b'_'))
            && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
    })
}
impl DeclId<'_> {
    pub fn canonical(&self) -> Result<Vec<u8>, &'static str> {
        text(self.package_instance, 512)?;
        text(self.scope, 4096)?;
        text(self.name, 512)?;
        if !matches!(self.kind, "function"|"method"|"constructor"|"type"|"field"|"actor"|"constant") {
            return Err("unsupported declaration kind");
        }
        let tag = match self.scope_kind {
            "namespace" if namespace(self.scope) => b'N',
            "file" if self.scope.ends_with(".atto") && !self.scope.contains(['\\', ':'])
                && self.scope.split('/').all(|p| !matches!(p, ""|"."|"..")) => b'F',
            _ => return Err("invalid scope"),
        };
        let mut out = Vec::new();
        push(&mut out, DOMAIN)?;
        field(&mut out, self.package_instance)?;
        push(&mut out, &[tag])?;
        field(&mut out, self.scope)?;
        sequence(&mut out, self.enclosing)?;
        field(&mut out, self.kind)?;
        field(&mut out, self.name)?;
        sequence(&mut out, self.overload)?;
        Ok(out)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    const BASE: DeclId<'static> = DeclId {
        package_instance: "workspace:shop", scope_kind: "namespace", scope: "net.http",
        enclosing: &[], kind: "function", name: "send", overload: &["int"],
    };
    #[test]
    fn shared_golden() {
        use std::fmt::Write;
        let mut hex = String::new();
        for b in BASE.canonical().unwrap() { write!(&mut hex, "{b:02x}").unwrap(); }
        assert_eq!(hex, concat!(
            "6174746f2e696e6372656d656e74616c2e6465636c2d69642e763100",
            "0000000e776f726b73706163653a73686f704e000000086e65742e68747470",
            "000000000000000866756e6374696f6e0000000473656e640000000100000003696e74"));
    }
    #[test]
    fn scope_and_bounds() {
        for bad in [
            DeclId {scope:"a..b", ..BASE},
            DeclId {scope_kind:"file",scope:"../a.atto",..BASE},
            DeclId {scope_kind:"file",scope:"/a.atto",..BASE},
            DeclId {scope_kind:"file",scope:"a\\b.atto",..BASE},
            DeclId {name:"x\0y",..BASE},
            DeclId {package_instance:"",..BASE},
        ] { assert!(bad.canonical().is_err()); }
        let large = "x".repeat(4096);
        let sequence = vec![large.as_str();128];
        assert!(DeclId {overload:&sequence,..BASE}.canonical().is_err());
        assert_ne!(DeclId {name:"é",..BASE}.canonical(),DeclId {name:"e\u{0301}",..BASE}.canonical());
    }
    #[test]
    fn exact_utf8_and_aggregate_bounds() {
        for value in ["é".repeat(256), "😀".repeat(128)] {
            assert!(DeclId {name:&value,..BASE}.canonical().is_ok());
            assert!(DeclId {package_instance:&value,..BASE}.canonical().is_ok());
            let longer = value + "a";
            assert!(DeclId {name:&longer,..BASE}.canonical().is_err());
            assert!(DeclId {package_instance:&longer,..BASE}.canonical().is_err());
        }
        for value in ["é".repeat(2048), "😀".repeat(1024)] {
            assert!(DeclId {enclosing:&[&value],..BASE}.canonical().is_ok());
            assert!(DeclId {overload:&[&value],..BASE}.canonical().is_ok());
            let longer = value + "a";
            assert!(DeclId {enclosing:&[&longer],..BASE}.canonical().is_err());
            assert!(DeclId {overload:&[&longer],..BASE}.canonical().is_err());
        }
        let empty = DeclId {overload:&[],..BASE};
        let fixed = empty.canonical().unwrap().len();
        let full = "x".repeat(4096);
        for target in [MAX-1,MAX,MAX+1] {
            let rest = "x".repeat(target-fixed-16*4-15*4096);
            let mut fields = vec![full.as_str();15];
            fields.push(rest.as_str());
            for id in [
                DeclId {enclosing:&fields,..empty},
                DeclId {overload:&fields,..empty},
                DeclId {enclosing:&fields[..8],overload:&fields[8..],..empty},
            ] {
                if target <= MAX {
                    assert_eq!(id.canonical().unwrap().len(),target);
                } else {
                    assert!(id.canonical().is_err());
                }
            }
        }
        for n in [127,128,129] {
            let fields = vec!["x";n];
            for id in [DeclId {enclosing:&fields,..empty},DeclId {overload:&fields,..empty}] {
                if n <= 128 {
                    assert_eq!(id.canonical().unwrap().len(),fixed+5*n);
                } else {
                    assert!(id.canonical().is_err());
                }
            }
        }
    }
    #[test]
    fn exhaustive_canonical_roundtrip() {
        // Independent decoder; bounds-checked by Rust slicing. The test only
        // reads valid encoder output, not arbitrary external bytes.
        fn take<'a>(data: &mut &'a [u8], n: usize) -> &'a [u8] {
            let (a,b)=data.split_at(n); *data=b; a
        }
        fn count(data: &mut &[u8]) -> usize {
            u32::from_be_bytes(take(data,4).try_into().unwrap()) as usize
        }
        fn field<'a>(data: &mut &'a [u8]) -> &'a str {
            let n=count(data); std::str::from_utf8(take(data,n)).unwrap()
        }
        fn sequence<'a>(data: &mut &'a [u8]) -> Vec<&'a str> {
            (0..count(data)).map(|_| field(data)).collect()
        }
        let pa=format!("p_{}", "a".repeat(64));
        let pb=format!("p_{}", "b".repeat(64));
        let paths: [&[&str];4]=[&[],&["a"],&["a","bc"],&["ab","c"]];
        let overloads: [&[&str];4]=[&[],&["int"],&["x","yz"],&["xy","z"]];
        let mut seen=HashSet::new();
        for pkg in ["workspace:shop",pa.as_str(),pb.as_str()] {
            for (scope_kind,scope) in [("namespace","a"),("namespace","a.b"),("file","a.atto"),("file","a/b.atto")] {
                for enclosing in paths { for kind in ["function","method","constructor","type","field","actor","constant"] {
                    for name in ["f","ab","a:b","é","e\u{0301}"] { for overload in overloads {
                        let id=DeclId {package_instance:pkg,scope_kind,scope,enclosing,kind,name,overload};
                        let bytes=id.canonical().unwrap();
                        let mut data=bytes.as_slice();
                        assert_eq!(take(&mut data,DOMAIN.len()),DOMAIN);
                        assert_eq!(field(&mut data),pkg);
                        assert_eq!(take(&mut data,1),if scope_kind=="namespace" {b"N"} else {b"F"});
                        assert_eq!(field(&mut data),scope);
                        assert_eq!(sequence(&mut data),enclosing);
                        assert_eq!(field(&mut data),kind);
                        assert_eq!(field(&mut data),name);
                        assert_eq!(sequence(&mut data),overload);
                        assert!(data.is_empty());
                        assert!(seen.insert(bytes));
                    }}
                }}
            }
        }
        assert_eq!(seen.len(),6720);
        println!("DECL_ID_RUST_ROUNDTRIP=6720");
    }
}
