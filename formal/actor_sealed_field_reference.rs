//! Portable sealed-field admission reference. No AST or runtime authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scalar { Int, Bool }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Binding { Let, Val }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Identity<'a> { package: &'a str, namespace: &'a str, actor: &'a str }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Field<'a> { name: &'a str, ty: Scalar, binding: Binding, initialized: bool }
#[derive(Clone, Copy, Debug)]
struct Requirement<'a> {
    name: &'a str, ty: Scalar, binding: Binding,
    borrowed: bool, generic: bool, mutable_referent: bool,
}
// Java Character.isWhitespace over canonical Unicode scalar metadata.
// Not an identifier grammar, provenance proof, or runtime capability.
fn metadata_blank(name: &str) -> bool {
    name.chars().all(|c| matches!(c,
        '\u{0009}'..='\u{000D}' | '\u{001C}'..='\u{0020}' | '\u{1680}' |
        '\u{2000}'..='\u{2006}' | '\u{2008}'..='\u{200A}' |
        '\u{2028}' | '\u{2029}' | '\u{205F}' | '\u{3000}'))
}
fn admits(required_owner: Identity<'_>, actual_owner: Identity<'_>, flags: u8,
          req: Requirement<'_>, fields: &[Field<'_>]) -> bool {
    if required_owner != actual_owner || metadata_blank(required_owner.package)
        || metadata_blank(required_owner.namespace) || metadata_blank(required_owner.actor)
        || metadata_blank(req.name) || flags != 3 || req.borrowed || req.generic
        || (req.binding == Binding::Let && req.mutable_referent) {
        return false;
    }
    let mut count = 0_u8;
    let mut valid = false;
    for f in fields {
        if metadata_blank(f.name) { return false; }
        if f.name != req.name { continue; }
        count = (count + 1).min(2);
        valid |= f.initialized && f.ty == req.ty && f.binding == req.binding;
    }
    count == 1 && valid
}
const OWNER: Identity<'static> = Identity { package: "pkg", namespace: "billing", actor: "Worker" };
fn oracle(owner: Identity<'_>, flags: u8, req: Requirement<'_>, fields: &[Field<'_>]) -> bool {
    let named = fields.iter().filter(|f| f.name == req.name).count();
    let exact = Field { name: req.name, ty: req.ty, binding: req.binding, initialized: true };
    let valid = fields.iter().filter(|f| **f == exact).count();
    owner == OWNER && flags == 3 && !req.borrowed && !req.generic
        && (req.binding == Binding::Val || !req.mutable_referent) && named == 1 && valid == 1
}
#[derive(Default)]
struct Counts { checked: u64, accepted: u64 }
impl Counts {
    fn compare(&mut self, owner: Identity<'_>, flags: u8, req: Requirement<'_>, fields: &[Field<'_>]) {
        let actual = admits(OWNER, owner, flags, req, fields);
        assert_eq!(actual, oracle(owner, flags, req, fields), "{owner:?} {flags} {req:?}");
        self.checked += 1;
        self.accepted += if actual { 1 } else { 0 };
    }
    fn enumerate(&mut self, req: Requirement<'static>, fields: &mut Vec<Field<'static>>,
                 alphabet: &[Field<'static>], left: usize) {
        self.compare(OWNER, 3, req, fields);
        if left == 0 { return; }
        for f in alphabet {
            fields.push(*f);
            self.enumerate(req, fields, alphabet, left - 1);
            let _ = fields.pop();
        }
    }
}
fn main() {
    let types = [Scalar::Int, Scalar::Bool];
    let bindings = [Binding::Let, Binding::Val];
    let owners = [OWNER, Identity { package: "other", ..OWNER },
        Identity { namespace: "other", ..OWNER }, Identity { actor: "Other", ..OWNER }];
    let mut alphabet = Vec::new();
    for name in ["counter", "other"] {
        for ty in types { for binding in bindings { for initialized in [false, true] {
            alphabet.push(Field { name, ty, binding, initialized });
        } } }
    }
    let mut c = Counts::default();
    for ty in types { for binding in bindings {
        let req = Requirement { name: "counter", ty, binding, borrowed: false, generic: false, mutable_referent: false };
        c.enumerate(req, &mut Vec::new(), &alphabet, 4);
        for owner in owners { for flags in 0..16 {
            for borrowed in [false, true] { for generic in [false, true] { for mutable_referent in [false, true] {
                c.compare(owner, flags, Requirement { borrowed, generic, mutable_referent, ..req },
                    &[Field { name: req.name, ty, binding, initialized: true }]);
            } } }
        } }
    } }
    assert_eq!((c.checked, c.accepted), (281668, 9034));
    let req = Requirement { name: "counter", ty: Scalar::Int, binding: Binding::Let,
        borrowed: false, generic: false, mutable_referent: false };
    let good = Field { name: req.name, ty: req.ty, binding: req.binding, initialized: true };
    let mut large = vec![Field { name: "other", ..good }; 1_048_576];
    large.push(good);
    c.compare(OWNER, 3, req, &large);
    assert!(admits(OWNER, OWNER, 3, req, &large));
    large.push(Field { initialized: false, ..good });
    c.compare(OWNER, 3, req, &large);
    assert!(!admits(OWNER, OWNER, 3, req, &large));
    assert!(!admits(OWNER, OWNER, 19, req, &[good]));
    let missing = Identity { package: "", ..OWNER };
    assert!(!admits(missing, missing, 3, req, &[good]));
    for blank in ["", " ", "\t\r\n", "\u{001c}\u{001f}", "\u{1680}", "\u{2028} ", "\u{3000}"] {
        assert!(metadata_blank(blank));
        for bad in [Identity { package: blank, ..OWNER }, Identity { namespace: blank, ..OWNER },
                    Identity { actor: blank, ..OWNER }] {
            assert!(!admits(bad, bad, 3, req, &[good]));
        }
        let bad_req = Requirement { name: blank, ..req };
        let bad_field = Field { name: blank, ..good };
        assert!(!admits(OWNER, OWNER, 3, bad_req, &[bad_field]));
        assert!(!admits(OWNER, OWNER, 3, req, &[good, bad_field]));
    }
    for n in 0..128u32 {
        let ch = char::from_u32(n).expect("ASCII");
        let mut bytes = [0u8; 4];
        assert_eq!(metadata_blank(ch.encode_utf8(&mut bytes)), (9..=13).contains(&n) || (28..=32).contains(&n));
    }
    for nonblank in ["\u{00a0}", "\u{0085}", "\u{2007}", "\u{202f}", " \u{2000} X"] {
        assert!(!metadata_blank(nonblank));
    }
    println!("SEALED_FIELD_RUST_REFERENCE cases={} accepted={} rejected={}", c.checked, c.accepted, c.checked-c.accepted);
}
