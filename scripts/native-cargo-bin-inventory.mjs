// Structural native Cargo executable inventory gate. Not a build receipt.
const EXPECTED_NATIVE_BINS=[["atto_telemetry_ids","src/bin/atto_telemetry_ids.rs"],["ci_verify","src/bin/ci_verify.rs"],["oresc","src/main.rs"]];
export function nativeBinInventory(s) {
  const deny=msg=>{throw Error("NATIVE_BIN_INVENTORY_DENIED: "+msg);};
  const packageSection=s.match(/^\[package\][ \t]*\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m);
  if(!packageSection||!/^autobins[ \t]*=[ \t]*false[ \t]*$/m.test(packageSection[1]))deny("native package must disable implicit bins");
  const sections=[...s.matchAll(/^\[\[bin\]\][ \t]*\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/gm)];
  const pairs=sections.map(([,block])=>{
    const names=[...block.matchAll(/^name[ \t]*=[ \t]*"([^"]+)"[ \t]*$/gm)];
    const paths=[...block.matchAll(/^path[ \t]*=[ \t]*"([^"]+)"[ \t]*$/gm)];
    if(names.length!==1||paths.length!==1)deny("bin name/path must be unique and explicit");
    return [names[0][1],paths[0][1]];
  }).sort((a,b)=>a[0].localeCompare(b[0]));
  if(JSON.stringify(pairs)!==JSON.stringify(EXPECTED_NATIVE_BINS))deny("exact named native CLI/utility inventory changed");
  return pairs;
}
export function checkMutations(s,validate) {
 const mutations=[
 x=>x.replace("autobins = false","autobins = true"),
 x=>x.replace("autobins = false",""),
 x=>x.replace('name = "ci_verify"','name = "extra"'),
 x=>x.replace('path = "src/bin/ci_verify.rs"','path = "src/main.rs"'),
 x=>x+'\n[[bin]]\nname = "unexpected"\npath = "src/bin/extra.rs"\n',
 x=>x+'\n[[bin]]\nname = "oresc"\npath = "src/main.rs"\n',
 x=>x.replace(/\n\[\[bin\]\]\nname = "ci_verify"\npath = "src\/bin\/ci_verify.rs"\n/,""),
 x=>x.replace('name = "oresc"','name = "oresc"\nname = "oresc"')
 ];
 for(const mutate of mutations){let denied=false;try{validate(mutate(s));}catch(e){if(!String(e).includes("NATIVE_BIN_INVENTORY_DENIED"))throw e;denied=true;}if(!denied)throw Error("mutation escaped");}
 return mutations.length;
}
