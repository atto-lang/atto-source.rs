// Immutable original six-case inventory: changes require explicit contract review.
export const expectedInventory = [
  [
    "pass/read-loan.atto",
    "aead454081e5b3ea694cbedcf02b6813bd9f1037",
    null
  ],
  [
    "fail/read-loan.atto",
    "5ace45803919ae7fb5cbd423ae7b8a0290c23e11",
    "E_BORROW"
  ],
  [
    "pass/write-loan.atto",
    "cfdd50415dd0da35bb892dc6f48793eacf19c034",
    null
  ],
  [
    "fail/write-loan.atto",
    "fe4d678bd282c9af3331cfd778c78c7d6628bf16",
    "E_BORROW"
  ],
  [
    "fail/take.atto",
    "3874d4012c85f5e522458944949ffa9f2a3da22c",
    "E_MOVED"
  ],
  [
    "fail/suspension.atto",
    "9b25e1005b9b5436cbb011df7eace1ccab94961f",
    "E_LOAN_SUSPEND"
  ]
];
export function validateBorrowManifest(manifest, inventory) {
  const need=(condition,message)=>{if(!condition)throw Error(message)};
  need(manifest?.schema==="atto.core.borrow-checker-guest-candidate-v1","unexpected manifest schema");
  need(manifest.status==="SOURCE_ONLY_NO_COMPILER_EXECUTION","manifest must not assert execution");
  need(Array.isArray(manifest.cases)&&manifest.cases.length===inventory.length,"incorrect case count");
  const byPath=new Map(inventory.map(([path,sha,error])=>["tests/fixtures/core-borrow-v1/"+path,{sha,error}]));
  const seen=new Set();
  for(const fixture of manifest.cases){
    const row=byPath.get(fixture?.path);
    need(row&&!seen.has(fixture.path),"unknown or duplicate case path");
    seen.add(fixture.path);
    need(fixture.git_blob_sha===row.sha,"fixture identity changed");
    need(fixture.status==="NOT_EXECUTED","fixture claims execution");
    need(fixture.requires_compiler_borrow_provenance===true,"missing borrow provenance requirement");
    need(fixture.expected_error===row.error,"diagnostic expectation changed");
    need(fixture.expected_exit===(row.error===null?42:null),"exit expectation changed");
    need(fixture.expected===(row.error===null?"EXECUTE_GUEST_EXIT_42":"REJECT_BEFORE_CODEGEN"),"case kind changed");
  }
  return true;
}
