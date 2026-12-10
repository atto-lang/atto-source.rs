//! Qualification of the actual candidate emitter, not a reference emitter.
use super::*;
use CandidateScalarKind::{Bool,Int};
use CandidateSsaExit::*;
use CandidateSsaExpr as E;
use std::{fs,path::PathBuf,process::Command};

fn block(phis:Vec<CandidateSsaPhi>,defs:Vec<CandidateSsaDef>,exit:CandidateSsaExit)->CandidateSsaBlock{
    CandidateSsaBlock{phis,defs,exit}
}
fn d(result:u32,expr:E)->CandidateSsaDef{CandidateSsaDef{result,expr}}
fn phi(result:u32,kind:CandidateScalarKind,incoming:Vec<(usize,u32)>)->CandidateSsaPhi{
    CandidateSsaPhi{result,kind,incoming}
}
// Independent logical ID interpreter: no allocation, liveness, frame or
// machine instruction helpers. Read every phi from the predecessor snapshot.
fn interpret(b:&[CandidateSsaBlock])->i64{
    let mut values=BTreeMap::<u32,i64>::new();
    let(mut pc,mut pred)=(0usize,None);
    for _ in 0..b.len(){
        let x=&b[pc];
        let phis=x.phis.iter().map(|p|{
            let from=pred.expect("entry has no phi");
            let src=p.incoming.iter().find(|&&(i,_)|i==from).expect("incoming edge").1;
            (p.result,values[&src])
        }).collect::<Vec<_>>();
        values.extend(phis);
        for def in &x.defs{
            let v=match def.expr{E::Bool(v)=>if v{1}else{0},E::Int(v)=>v,E::Copy{source,..}=>values[&source],E::FloatBits(_)=>panic!("unsupported fixture")};
            values.insert(def.result,v);
        }
        let next=match x.exit{
            Return(v)=>return values[&v],
            Goto(t)=>t,
            Branch{condition,yes,no}=>match values[&condition]{0=>no,1=>yes,_=>panic!("noncanonical Boolean")},
        };
        assert!(next>pc && next<b.len());pred=Some(pc);pc=next;
    }
    panic!("DAG exceeded fuel")
}
fn corpus()->Vec<(Vec<CandidateSsaBlock>,CandidateScalarKind)>{
    let vals=[0,1,-1,17,-19,i64::MIN,i64::MAX,0x123456789abcdef];
    let mut cases=Vec::new();
    for c in [false,true]{
        for a in vals{for b in vals{
            cases.push((vec![
                block(vec![],vec![d(40,E::Bool(c)),d(2,E::Copy{source:40,kind:Bool})],Branch{condition:2,yes:1,no:2}),
                block(vec![],vec![d(100,E::Int(a))],Goto(3)),
                block(vec![],vec![d(7,E::Int(b))],Goto(3)),
                block(vec![phi(9,Int,vec![(1,100),(2,7)])],vec![d(8,E::Copy{source:9,kind:Int})],Return(8)),
            ],Int));
        }}
        for a in [false,true]{for b in [false,true]{
            cases.push((vec![
                block(vec![],vec![d(1,E::Bool(c))],Branch{condition:1,yes:1,no:2}),
                block(vec![],vec![d(2,E::Bool(a))],Goto(3)),
                block(vec![],vec![d(3,E::Bool(b))],Goto(3)),
                block(vec![phi(4,Bool,vec![(1,2),(2,3)])],vec![d(5,E::Copy{source:4,kind:Bool})],Return(5)),
            ],Bool));
        }}
        for c2 in [false,true]{
            // Two simultaneous phis, one dead, and two separate returns.
            cases.push((vec![
                block(vec![],vec![d(1,E::Bool(c)),d(2,E::Bool(c2)),d(3,E::Int(31)),d(4,E::Int(-47))],Branch{condition:1,yes:1,no:2}),
                block(vec![],vec![],Goto(3)),
                block(vec![],vec![],Goto(3)),
                block(vec![phi(5,Int,vec![(1,3),(2,4)]),phi(6,Int,vec![(1,4),(2,3)])],vec![],Branch{condition:2,yes:4,no:5}),
                block(vec![],vec![],Return(5)),
                block(vec![],vec![],Return(6)),
            ],Int));
        }
    }
    // Full 128-slot cap, and sparse ID / single-block return.
    cases.push((vec![block(vec![],(0..128).map(|i|d(i,E::Int(i as i64-63))).collect(),Return(127))],Int));
    cases.push((vec![block(vec![],vec![d(u32::MAX,E::Bool(true))],Return(u32::MAX))],Bool));
    // Two successors use a copied Bool phi as their branch condition.
    // Equal and unequal incoming facts, both dynamically selected predecessors.
    for selector in [false,true]{for a in [false,true]{for b in [false,true]{
        cases.push((vec![
            block(vec![],vec![d(1,E::Bool(selector))],Branch{condition:1,yes:1,no:2}),
            block(vec![],vec![d(2,E::Bool(a))],Goto(3)),
            block(vec![],vec![d(3,E::Bool(b))],Goto(3)),
            block(vec![phi(4,Bool,vec![(1,2),(2,3)])],vec![d(5,E::Copy{source:4,kind:Bool})],Branch{condition:5,yes:4,no:5}),
            block(vec![],vec![d(6,E::Int(11))],Return(6)),
            block(vec![],vec![d(7,E::Int(-17))],Return(7)),
        ],Int));
    }}}
    // Reachable predecessor whose direct join edge is removed.
    for selector in [false,true]{for inner in [false,true]{
        cases.push((vec![
            block(vec![],vec![d(1,E::Bool(selector))],Branch{condition:1,yes:1,no:2}),
            block(vec![],vec![d(2,E::Bool(inner)),d(3,E::Int(99))],Branch{condition:2,yes:3,no:2}),
            block(vec![],vec![d(4,E::Int(17))],Goto(3)),
            block(vec![phi(5,Int,vec![(1,3),(2,4)])],vec![],Return(5)),
        ],Int));
    }}
    // Retain all operands of the live phi; remove the dead phi and copy chain.
    for selector in [false,true]{
        cases.push((vec![
            block(vec![],vec![d(1,E::Bool(selector))],Branch{condition:1,yes:1,no:2}),
            block(vec![],vec![d(2,E::Int(17)),d(3,E::Int(99))],Goto(3)),
            block(vec![],vec![d(4,E::Int(-19)),d(5,E::Int(88))],Goto(3)),
            block(vec![phi(6,Int,vec![(1,2),(2,4)]),phi(7,Int,vec![(1,3),(2,5)])],
                vec![d(8,E::Copy{source:7,kind:Int}),d(9,E::Copy{source:6,kind:Int})],Return(9)),
        ],Int));
    }
    // Redundant single-edge phi after an agreeing or disagreeing two-edge phi.
    for selector in [false,true]{for same in [false,true]{
        cases.push((vec![
            block(vec![],vec![d(1,E::Bool(selector)),d(2,E::Int(17)),d(3,E::Int(-19))],Branch{condition:1,yes:1,no:2}),
            block(vec![],vec![d(4,E::Copy{source:2,kind:Int})],Goto(3)),
            block(vec![],vec![d(5,E::Copy{source:if same{2}else{3},kind:Int})],Goto(3)),
            block(vec![phi(6,Int,vec![(1,4),(2,5)])],vec![d(7,E::Copy{source:6,kind:Int})],Goto(4)),
            block(vec![phi(8,Int,vec![(3,7)])],vec![d(9,E::Copy{source:8,kind:Int})],Return(9)),
        ],Int));
    }}
    // Interleaved linear chains entering the same phi join.
    for selector in [false,true]{
        cases.push((vec![
            block(vec![],vec![d(1,E::Bool(selector))],Branch{condition:1,yes:1,no:2}),
            block(vec![],vec![d(2,E::Int(17))],Goto(3)),
            block(vec![],vec![d(3,E::Int(-19))],Goto(4)),
            block(vec![],vec![d(4,E::Copy{source:2,kind:Int})],Goto(5)),
            block(vec![],vec![d(5,E::Copy{source:3,kind:Int})],Goto(5)),
            block(vec![phi(6,Int,vec![(3,4),(4,5)])],vec![],Return(6)),
        ],Int));
    }
    cases
}
#[test]
fn ssa_leaf_differential_interpreter_census(){
    let c=corpus();
    assert_eq!(c.len(),162);
    let observed=c.iter().map(|(b,_)|interpret(b)).collect::<Vec<_>>();
    assert_eq!(observed[0],0);
    assert_eq!(observed[1],1);
    assert_eq!(observed[140],64);
    assert_eq!(observed[141],1);
    for (b,k) in c{
        verify_candidate_ssa(&b,k).unwrap();
        for target in [CandidateTarget::X86_64SysV,CandidateTarget::Aarch64]{
            let result=candidate_leaf_function(&b,k,target).unwrap();
            assert!(result.frame_size<=1040&&result.frame_size%16==0);
            let reused=candidate_leaf_function_reusing_spills(&b,k,target).unwrap();
            assert!(reused.frame_size<=1040&&reused.frame_size%16==0);
            let mixed=candidate_leaf_function_mixed(&b,k,target).unwrap();
            assert!(mixed.frame_size<=1040&&mixed.frame_size%16==0);
            let direct=candidate_leaf_function_mixed_direct(&b,k,target).unwrap();
            assert_eq!(direct.frame_size,mixed.frame_size);
            let constants=candidate_leaf_function_mixed_constants(&b,k,target).unwrap();
            assert_eq!(constants.frame_size,direct.frame_size);
            let phi_constants=candidate_leaf_function_mixed_phi_constants(&b,k,target).unwrap();
            assert_eq!(phi_constants.frame_size,constants.frame_size);
            let compact=candidate_prune_scalar_cfg(&b,k).unwrap();
            assert_eq!(interpret(&compact),interpret(&b));
            let pruned=candidate_leaf_function_mixed_pruned(&b,k,target).unwrap();
            assert!(pruned.frame_size<=1040&&pruned.frame_size%16==0);
            let reduced=candidate_eliminate_dead_scalar_defs(&compact,k).unwrap();
            assert_eq!(interpret(&reduced),interpret(&b));
            let dce=candidate_leaf_function_mixed_dead_defs(&b,k,target).unwrap();
            assert!(dce.frame_size<=1040&&dce.frame_size%16==0);
            let propagated=candidate_propagate_scalar_copies(&compact,k).unwrap();
            assert_eq!(interpret(&propagated),interpret(&b));
            let copied=candidate_leaf_function_mixed_copy_propagation(&b,k,target).unwrap();
            assert!(copied.frame_size<=1040&&copied.frame_size%16==0);
            let fixed=candidate_optimize_scalar_fixed_point(&b,k).unwrap();
            assert_eq!(interpret(&fixed),interpret(&b));
            assert_eq!(candidate_optimize_scalar_fixed_point(&fixed,k).unwrap(),fixed);
            let optimized=candidate_leaf_function_mixed_fixed_point(&b,k,target).unwrap();
            assert!(optimized.frame_size<=1040&&optimized.frame_size%16==0);
        }
    }
}
struct Temp(PathBuf);
impl Drop for Temp{fn drop(&mut self){let _=fs::remove_dir_all(&self.0);}}
fn run(c:&mut Command){
    let output=c.output().expect("qualification tool unavailable");
    assert!(output.status.success(),"{c:?}: {}",String::from_utf8_lossy(&output.stderr));
}
/// Explicit hosted qualification: never silently skip due to missing tools.
#[test]
#[ignore = "requires Linux x86_64, clang, timeout and ARM cross-assembler"]
fn ssa_leaf_differential_native_actual_output(){
    assert!(cfg!(all(target_os="linux",target_arch="x86_64")));
    let dir=Temp(std::env::temp_dir().join(format!("atto-leaf-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())));
    fs::create_dir(&dir.0).unwrap();
    let mut x86=String::new();let mut arm=String::new();
    let mut harness=String::from("#include <stdint.h>\n#include <stdio.h>\nextern int atto_checked_call_v2(uint64_t (*f)(void), uint64_t *out);\n");
    let mut calls=String::new();
    let cases=corpus();
    for (i,(b,k)) in cases.iter().enumerate(){
        let expected=interpret(b) as u64;
        for mode in 0..10{
        let symbol=format!("atto_leaf_{i}_{mode}");
        for (target,out) in [(CandidateTarget::X86_64SysV,&mut x86),(CandidateTarget::Aarch64,&mut arm)]{
            let f=match mode{0=>candidate_leaf_function(b,*k,target),1=>candidate_leaf_function_reusing_spills(b,*k,target),2=>candidate_leaf_function_mixed(b,*k,target),3=>candidate_leaf_function_mixed_direct(b,*k,target),4=>candidate_leaf_function_mixed_constants(b,*k,target),5=>candidate_leaf_function_mixed_phi_constants(b,*k,target),6=>candidate_leaf_function_mixed_pruned(b,*k,target),7=>candidate_leaf_function_mixed_dead_defs(b,*k,target),8=>candidate_leaf_function_mixed_copy_propagation(b,*k,target),_=>candidate_leaf_function_mixed_fixed_point(b,*k,target)}.unwrap();
            // Rename only fixed emitter identifiers, to combine one object.
            let text=f.assembly.replace("atto_candidate_leaf",&symbol)
                .replace(".Lblock",&format!(".Lcase{i}_{mode}_block"))
                .replace(".Ledge",&format!(".Lcase{i}_{mode}_edge"));
            out.push_str(&text);
        }
        harness.push_str(&format!("extern uint64_t {symbol}(void);\n"));
        calls.push_str(&format!("for (unsigned j=0;j<16;j++) {{ uint64_t observed=0; if (atto_checked_call_v2({symbol}, &observed)!=1 || observed!=UINT64_C(0x{expected:016x})) {{ fprintf(stderr,\"case {i} mismatch\\n\"); return 1; }} }}\n"));
        }
    }
    harness.push_str("int main(void){\n");
    harness.push_str(&calls);
    harness.push_str("puts(\"ACTUAL_RUST_LEAF_NATIVE_PASS cases=162 modes=10 calls=25920\");return 0;}\n");
    fs::write(dir.0.join("x86.s"),x86).unwrap();
    fs::write(dir.0.join("arm.s"),arm).unwrap();
    fs::write(dir.0.join("harness.c"),harness).unwrap();
    fs::write(dir.0.join("abi.s"),include_str!("../../tests/ssa_leaf_abi_x86_64_v2.s")).unwrap();
    run(Command::new("clang").current_dir(&dir.0).args(["-std=c11","-O2","-Wall","-Wextra","-Werror","harness.c","x86.s","abi.s","-o","leaf"]));
    let output=Command::new("timeout").current_dir(&dir.0).args(["30s","./leaf"]).output().unwrap();
    assert!(output.status.success(),"native: {}",String::from_utf8_lossy(&output.stderr));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(),"ACTUAL_RUST_LEAF_NATIVE_PASS cases=162 modes=10 calls=25920");
    run(Command::new("clang").current_dir(&dir.0).args(["--target=aarch64-linux-gnu","-c","arm.s","-o","arm.o"]));
    println!("ACTUAL_RUST_LEAF_NATIVE_PASS cases=162 modes=10 calls=25920 ARM64 assembled=1620 ABI_checked=25920");
}
