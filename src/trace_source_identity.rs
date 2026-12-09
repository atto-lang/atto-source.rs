//! Compiler-host projection of already resolved macro source context.
//! Follows proposed atto-spec language/core-source-identity-macros-v1.md.
//! No parser/expander admission, declaration resolver, guest UUID ABI,
//! runtime trace identity, or collision-inventory qualification is implied.
const PREFIX: &[u8] = b"atto.source-id.v1\0";
const MAX_PREIMAGE: usize = 1024 * 1024;
const MAX_CHILD_DEPTH: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityError { InvalidText, InvalidPath, InvalidCoordinate, Budget }

fn valid_text(s: &str) -> Result<(), IdentityError> {
    if s.is_empty() || s.contains('\0') { return Err(IdentityError::InvalidText); }
    if s.len() > MAX_PREIMAGE { return Err(IdentityError::Budget); }
    Ok(())
}

fn valid_path(s: &str) -> Result<(), IdentityError> {
    valid_text(s)?;
    let b = s.as_bytes();
    if s.contains('\\') || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
        || s.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return Err(IdentityError::InvalidPath);
    }
    Ok(())
}

fn frame(domain: &str, package: &str, fields: &[&[u8]]) -> Result<Vec<u8>, IdentityError> {
    valid_text(package)?;
    let mut out = PREFIX.to_vec();
    for part in [domain.as_bytes(), package.as_bytes()].into_iter().chain(fields.iter().copied()) {
        let n = u32::try_from(part.len()).map_err(|_| IdentityError::Budget)?;
        let end = out.len().checked_add(4).and_then(|n| n.checked_add(part.len()))
            .ok_or(IdentityError::Budget)?;
        if end > MAX_PREIMAGE { return Err(IdentityError::Budget); }
        out.extend_from_slice(&n.to_be_bytes());
        out.extend_from_slice(part);
    }
    Ok(out)
}

pub fn uuid_v8(preimage: &[u8]) -> [u8; 16] {
    let digest = crate::sha256::sha256(preimage);
    let mut result = [0; 16];
    result.copy_from_slice(&digest[..16]);
    result[6] = (result[6] & 0x0f) | 0x80;
    result[8] = (result[8] & 0x3f) | 0x80;
    result
}

/// Already-resolved user-visible invocation context, never inferred from a
/// generated function name. Coordinates are one-based Unicode scalar counts.
/// Resolver must authenticate package/path/routine and exact source snapshot;
/// this API only validates the projection and preserves immutable lineage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceOrigin {
    package: String,
    path: String,
    routine: String,
    line: u32,
    column: u32,
    children: Vec<u32>,
}

impl TraceOrigin {
    pub fn new(package: &str, path: &str, routine: &str, line: u32, column: u32)
        -> Result<Self, IdentityError>
    {
        valid_text(package)?;
        valid_path(path)?;
        valid_text(routine)?;
        if line == 0 || column == 0 { return Err(IdentityError::InvalidCoordinate); }
        // Check combined size before copying the individual strings.
        frame("trace-site", package, &[path.as_bytes(), routine.as_bytes(),
            &line.to_be_bytes(), &column.to_be_bytes(), &[]])?;
        Ok(Self { package: package.into(), path: path.into(), routine: routine.into(),
            line, column, children: Vec::new() })
    }

    /// A forwarding expansion is identity on source context.
    pub fn forwarded(&self) -> Self { self.clone() }

    /// Child order must be assigned by the trusted expander, not a hash,
    /// source-name heuristic or optimizer visitation order.
    pub fn child(&self, ordinal: u32) -> Result<Self, IdentityError> {
        if self.children.len() >= MAX_CHILD_DEPTH { return Err(IdentityError::Budget); }
        let mut result = self.clone();
        result.children.push(ordinal);
        result.coordinate_preimage()?;
        Ok(result)
    }

    fn path_bytes(&self) -> Vec<u8> {
        self.children.iter().flat_map(|n| n.to_be_bytes()).collect()
    }

    pub fn coordinate_preimage(&self) -> Result<Vec<u8>, IdentityError> {
        frame("trace-site", &self.package, &[self.path.as_bytes(), self.routine.as_bytes(),
            &self.line.to_be_bytes(), &self.column.to_be_bytes(), &self.path_bytes()])
    }

    pub fn explicit_coordinate_preimage(&self, file: &str, routine_id: [u8; 16])
        -> Result<Vec<u8>, IdentityError>
    {
        valid_text(file)?;
        frame("trace-site-explicit", &self.package, &[file.as_bytes(), &routine_id,
            self.path.as_bytes(), &self.line.to_be_bytes(), &self.column.to_be_bytes(),
            &self.path_bytes()])
    }

    pub fn label_preimage(&self, label: &str) -> Result<Vec<u8>, IdentityError> {
        valid_text(label)?;
        frame("trace-label", &self.package, &[self.routine.as_bytes(), label.as_bytes()])
    }

    pub fn explicit_label_preimage(&self, key: &str, label: &str)
        -> Result<Vec<u8>, IdentityError>
    {
        explicit_label_preimage(&self.package, key, label)
    }
}

/// Explicit label overloads do not require an enclosing routine.
/// No declaration registration or duplicate-label admission is performed.
pub fn explicit_label_preimage(package: &str, key: &str, label: &str)
    -> Result<Vec<u8>, IdentityError>
{
    valid_text(key)?;
    valid_text(label)?;
    frame("trace-label-explicit", package, &[key.as_bytes(), label.as_bytes()])
}

pub fn file_label_preimage(package: &str, file: &str, routine_id: [u8; 16], label: &str)
    -> Result<Vec<u8>, IdentityError>
{
    valid_text(file)?;
    valid_text(label)?;
    frame("trace-label-file", package, &[file.as_bytes(), &routine_id, label.as_bytes()])
}

#[cfg(test)]
mod tests {
    use super::*;
    const PKG: &str = "org.example/payments";
    const ROUTINE: &str = "payments::process(int)";
    const PATH: &str = "src/pay.atto";
    const RAW: [u8; 16] = [0x00,0x11,0x22,0x33,0x44,0x55,0x86,0x77,0x88,0x99,0xaa,0xbb,0xcc,0xdd,0xee,0xff];

    fn context(line: u32, column: u32) -> TraceOrigin {
        TraceOrigin::new(PKG, PATH, ROUTINE, line, column).unwrap()
    }
    fn hex(preimage: Vec<u8>) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        for b in uuid_v8(&preimage) { write!(&mut out, "{b:02x}").unwrap(); }
        out
    }

    #[test]
    fn shared_trace_uuid_golden_answers() {
        // Shared atto-common-source #246 tests/source-identity-v1.tsv,
        // blob 872eca7879e49ac7a0cc21d454bd0ef7e37e443a (trace domains).
        let c = context(42, 16);
        assert_eq!(hex(c.coordinate_preimage().unwrap()), "80c20539e7e38dc8a9e1e2bf3320bc9c");
        assert_eq!(hex(context(42,17).coordinate_preimage().unwrap()), "5897533f931484a78deb7cc698ae124d");
        assert_eq!(hex(c.child(0).unwrap().forwarded().child(1).unwrap().coordinate_preimage().unwrap()),
            "5a47160c140a8c28b170799708f1f2d4");
        assert_eq!(hex(c.explicit_coordinate_preimage("pay.atto", RAW).unwrap()), "0791b872a10a8fd991ac4d52d77bf889");
        assert_eq!(hex(c.label_preimage("échec").unwrap()), "6b1835027e64836980c12e0c50460a7e");
        assert_eq!(hex(c.label_preimage("e\u{0301}chec").unwrap()), "b1b27f517b6c86d0b48f39d99f2850eb");
        assert_eq!(hex(c.explicit_label_preimage("payments.process","payment-failed").unwrap()), "af397159689682f293f65e8b1c720966");
        assert_eq!(hex(file_label_preimage(PKG,"pay.atto",RAW,"payment-failed").unwrap()), "2269e4e98cc08ba794352c5d6e0209fe");
    }

    #[test]
    fn finite_child_projection_and_relocation() {
        use std::collections::BTreeSet;
        let mut seen = BTreeSet::new();
        let origin = context(1,1);
        let label = origin.label_preimage("failed").unwrap();
        let stable = origin.explicit_label_preimage("payments.process","failed").unwrap();
        for line in 1..=8 { for col in 1..=8 { for a in 0..8 { for b in 0..8 {
            let c = context(line,col);
            let x = c.child(a).unwrap().child(b).unwrap();
            let y = c.forwarded().child(a).unwrap().forwarded().child(b).unwrap();
            let bytes = x.coordinate_preimage().unwrap();
            assert_eq!(bytes,y.coordinate_preimage().unwrap());
            assert!(seen.insert(bytes.clone())); // preimages, not UUID uniqueness
            let uuid = uuid_v8(&bytes);
            assert_eq!(uuid[6] >> 4,8);
            assert_eq!(uuid[8] >> 6,2);
            assert_eq!(x.label_preimage("failed").unwrap(),label);
            let moved = TraceOrigin::new(PKG,"moved.atto","renamed::f()",line,col).unwrap();
            assert_eq!(moved.explicit_label_preimage("payments.process","failed").unwrap(),stable);
        }}}}
        assert_eq!(seen.len(),4096);
    }

    #[test]
    fn malformed_and_budget_controls() {
        for path in ["", "/a.atto", "a//b.atto", "a/../b.atto", "./a.atto", "a/", "a\\b.atto", "C:a.atto", "D:/a.atto", "a\0b"] {
            assert!(TraceOrigin::new(PKG,path,ROUTINE,1,1).is_err(),"{path:?}");
        }
        assert!(TraceOrigin::new("",PATH,ROUTINE,1,1).is_err());
        assert!(TraceOrigin::new(PKG,PATH,"",1,1).is_err());
        assert!(TraceOrigin::new(PKG,PATH,ROUTINE,0,1).is_err());
        assert!(TraceOrigin::new(PKG,PATH,ROUTINE,1,0).is_err());
        let mut c = context(1,1);
        for _ in 0..MAX_CHILD_DEPTH { c = c.child(u32::MAX).unwrap(); }
        assert_eq!(c.child(0),Err(IdentityError::Budget));
        assert!(c.label_preimage("").is_err());
        assert!(explicit_label_preimage(PKG,"","ok").is_err());
        assert!(c.label_preimage(&"a".repeat(MAX_PREIMAGE)).is_err());
        assert!(c.label_preimage("x\0y").is_err());
        assert_ne!(context(42,16).child(0).unwrap().coordinate_preimage().unwrap(),
                   context(42,16).child(1).unwrap().coordinate_preimage().unwrap());
    }
}
