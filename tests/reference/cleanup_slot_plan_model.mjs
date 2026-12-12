// REFERENCE_ONLY: fixed candidate slot map; not production Rust execution.
function checkLayout(){
 const types=["int","int","bool","int","bool","bool","int","bool","bool"];
 const meta=[[1,"int"],[2,"bool"],[3,"int"],[4,"bool"],[5,"bool"]];
 function gate(claims){const seen=new Set();for(const [slot,type] of claims){if(slot<1||slot>=64||types[slot]!==type||seen.has(slot))return false;seen.add(slot)}return true}
 let cases=0,accepted=0;
 const slots=[...Array.from({length:65},(_,i)=>i),4294967295];
 for(const a of slots)for(const b of slots)for(const c of slots){const actual=gate([...meta,[a,"int"],[b,"bool"],[c,"bool"]]);const expected=a===6&&((b===7&&c===8)||(b===8&&c===7));if(actual!==expected)throw Error("oracle disagreement");cases++;accepted+=Number(actual)}
 return {cases,accepted,rejected:cases-accepted};
}
console.log(JSON.stringify(checkLayout()));
