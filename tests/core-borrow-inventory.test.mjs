import test from 'node:test';
import assert from 'node:assert/strict';
import {validateBorrowManifest,expectedInventory} from './core-borrow-inventory.mjs';
const original={
  "schema": "atto.core.borrow-checker-guest-candidate-v1",
  "status": "SOURCE_ONLY_NO_COMPILER_EXECUTION",
  "cases": [
    {
      "path": "tests/fixtures/core-borrow-v1/pass/read-loan.atto",
      "git_blob_sha": "aead454081e5b3ea694cbedcf02b6813bd9f1037",
      "expected": "EXECUTE_GUEST_EXIT_42",
      "expected_exit": 42,
      "expected_error": null,
      "status": "NOT_EXECUTED",
      "requires_compiler_borrow_provenance": true
    },
    {
      "path": "tests/fixtures/core-borrow-v1/fail/read-loan.atto",
      "git_blob_sha": "5ace45803919ae7fb5cbd423ae7b8a0290c23e11",
      "expected": "REJECT_BEFORE_CODEGEN",
      "expected_exit": null,
      "expected_error": "E_BORROW",
      "status": "NOT_EXECUTED",
      "requires_compiler_borrow_provenance": true
    },
    {
      "path": "tests/fixtures/core-borrow-v1/pass/write-loan.atto",
      "git_blob_sha": "cfdd50415dd0da35bb892dc6f48793eacf19c034",
      "expected": "EXECUTE_GUEST_EXIT_42",
      "expected_exit": 42,
      "expected_error": null,
      "status": "NOT_EXECUTED",
      "requires_compiler_borrow_provenance": true
    },
    {
      "path": "tests/fixtures/core-borrow-v1/fail/write-loan.atto",
      "git_blob_sha": "fe4d678bd282c9af3331cfd778c78c7d6628bf16",
      "expected": "REJECT_BEFORE_CODEGEN",
      "expected_exit": null,
      "expected_error": "E_BORROW",
      "status": "NOT_EXECUTED",
      "requires_compiler_borrow_provenance": true
    },
    {
      "path": "tests/fixtures/core-borrow-v1/fail/take.atto",
      "git_blob_sha": "3874d4012c85f5e522458944949ffa9f2a3da22c",
      "expected": "REJECT_BEFORE_CODEGEN",
      "expected_exit": null,
      "expected_error": "E_MOVED",
      "status": "NOT_EXECUTED",
      "requires_compiler_borrow_provenance": true
    },
    {
      "path": "tests/fixtures/core-borrow-v1/fail/suspension.atto",
      "git_blob_sha": "9b25e1005b9b5436cbb011df7eace1ccab94961f",
      "expected": "REJECT_BEFORE_CODEGEN",
      "expected_exit": null,
      "expected_error": "E_LOAN_SUSPEND",
      "status": "NOT_EXECUTED",
      "requires_compiler_borrow_provenance": true
    }
  ]
};
test('original six cases',()=>assert.equal(validateBorrowManifest(original,expectedInventory),true));
const variants = [["duplicate",x=>x.cases[1]={...x.cases[0]}],
["omission",x=>x.cases.pop()],
["digest",x=>x.cases[0].git_blob_sha="0".repeat(40)],
["positive exit",x=>x.cases[0].expected_exit=0],
["diagnostic",x=>x.cases[1].expected_error="E_UNKNOWN_TYPE"],
["case kind",x=>x.cases[1].expected="EXECUTE_GUEST_EXIT_42"],
["fake pass",x=>x.cases[0].status="PASS"],
["provenance",x=>x.cases[0].requires_compiler_borrow_provenance=false],
["manifest pass",x=>x.status="PASS"],
["wrong path",x=>x.cases[0].path="../read-loan.atto"]];
for(const [name,mutate] of variants) test('rejects '+name,()=>{const x=structuredClone(original);mutate(x);assert.throws(()=>validateBorrowManifest(x,expectedInventory));});
