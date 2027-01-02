//! What a `catch` sees of arithmetic: for every operation and every pair of numbers near a limit, either the result or the
//! handler. The machine would trap on a fault, and nothing could catch that.
#[path = "support/machine.rs"]
mod machine;

use atto_assembly_validator::structured::plan_tenant;
use std::path::Path;

const EDGES: [i64; 17] = [
    0,
    1,
    -1,
    2,
    -2,
    3,
    62,
    63,
    64,
    -3037000500,
    3037000499,
    3037000500,
    i64::MAX / 2 + 1,
    i64::MAX - 1,
    i64::MAX,
    i64::MIN + 1,
    i64::MIN,
];

type Meaning = fn(i128, i128) -> Option<i128>;
const OPERATIONS: [(&str, Meaning); 10] = [
    ("x + y", |x, y| Some(x + y)),
    ("x - y", |x, y| Some(x - y)),
    ("x * y", |x, y| Some(x * y)),
    ("(-x) + (y - y)", |x, _| Some(-x)),
    ("Integer.div_trunc(x, y)", |x, y| (y != 0).then(|| x / y)),
    ("Integer.rem(x, y)", |x, y| (y != 0).then(|| x % y)),
    ("Integer.mod(x, y)", |x, y| (y != 0).then(|| x.rem_euclid(y))),
    ("x <<< y", |x, y| (0..64).contains(&y).then(|| i128::from((x as i64) << y))),
    ("x >>> y", |x, y| (0..64).contains(&y).then(|| i128::from((x as u64 >> y) as i64))),
    ("x ashr y", |x, y| (0..64).contains(&y).then(|| x >> y)),
];

fn number(value: i64) -> String {
    match value {
        i64::MIN => format!("(0 - {} - 1)", i64::MAX),
        value if value < 0 => format!("(0 - {})", -value),
        value => value.to_string(),
    }
}

/// The replies to the numbers of all pairs, and 77 in the place of a caught error.
fn replies(name: &str, pick: &str, body: &str, count: usize) -> Vec<i64> {
    let source = format!(
        "define class N implements UnaryRequest<R> as\n  pub val int n;\nend\ndefine class R as\n  pub val int r;\nend\n{pick}\
         define serial actor A receives N sends R as\n  state {{ let int turns = 0; }}\n  receive(ActorMail<N> mail): void {{\n\
         let int out = 0;\n{body}\n    mail.respond_with(new R(out)).unwrap();\n    return;\n  }}\nend\npub fnc main(): int {{ return 0; }}\n"
    );
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name).with_extension("atto");
    std::fs::write(&path, &source).expect("write");
    let program = atto_nominal_source::parse_file(&path).unwrap_or_else(|error| panic!("{error}\n{source}"));
    let module = atto_nominal_attoassembly::compile(&program)
        .unwrap_or_else(|error| panic!("{error}\n{source}"))
        .remove(0)
        .module;
    let plan = plan_tenant(&module).expect("a valid module");
    let mut kept = machine::empty(&plan);
    (0..count as i64)
        .map(|n| {
            machine::turn(&plan, &[n], &mut kept, 1_000_000)
                .unwrap_or_else(|_| panic!("turn {n} failed\n{source}"))
                .0[0]
        })
        .collect()
}

#[test]
fn a_catch_gets_exactly_the_faults() {
    let picked: String = (EDGES.iter().enumerate())
        .map(|(at, value)| format!("  if at == {at} do return {}; fi\n", number(*value)))
        .collect();
    let pick = format!("fnc pick(int at): int {{\n{picked}  return 0;\n}}\n");
    let pairs = EDGES.len() * EDGES.len();
    let expected = |meaning: Meaning, x: i64, y: i64| {
        let fits = meaning(x.into(), y.into()).and_then(|result| i64::try_from(result).ok());
        fits.unwrap_or(77)
    };
    let mut caught = 0;
    for (index, (operation, meaning)) in OPERATIONS.iter().enumerate() {
        // Both operands unknown to the compiler, in the receiver and in a function that it calls.
        let helper = format!("{pick}fnc apply(int x, int y): int {{ return {operation}; }}\n");
        let both = format!(
            "    val int x = pick(Integer.div_trunc(mail.value.n, {0}));\n    val int y = pick(Integer.rem(mail.value.n, {0}));\n",
            EDGES.len()
        );
        for (way, value) in [("here", *operation), ("called", "apply(x, y)")] {
            let body = format!("{both}    try {{ set out <- {value}; }} catch (e) {{ set out <- 77; }}");
            for (n, reply) in replies(&format!("fault{index}{way}"), &helper, &body, pairs)
                .into_iter()
                .enumerate()
            {
                let (x, y) = (EDGES[n / EDGES.len()], EDGES[n % EDGES.len()]);
                assert_eq!(reply, expected(*meaning, x, y), "{operation} {way} with x = {x}, y = {y}");
                caught += usize::from(reply == 77);
            }
        }
        // One of them a constant.
        for (at, constant) in EDGES.iter().enumerate().filter(|(_, constant)| **constant != i64::MIN) {
            for known in ["x", "y"] {
                let value = operation.replace(known, &number(*constant));
                let other = if known == "x" { "y" } else { "x" };
                let body =
                    format!("    val int {other} = pick(mail.value.n);\n    try {{ set out <- {value}; }} catch (e) {{ set out <- 77; }}");
                let name = format!("fault{index}{known}{at}");
                for (n, reply) in replies(&name, &pick, &body, EDGES.len()).into_iter().enumerate() {
                    let (x, y) = if known == "x" {
                        (*constant, EDGES[n])
                    } else {
                        (EDGES[n], *constant)
                    };
                    assert_eq!(reply, expected(*meaning, x, y), "{value} with x = {x}, y = {y}");
                }
            }
        }
    }
    assert!(caught > 1000, "{caught}");
}
