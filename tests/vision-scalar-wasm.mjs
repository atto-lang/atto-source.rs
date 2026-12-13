import assert from 'node:assert/strict';
import {mkdtempSync,writeFileSync,readFileSync,rmSync,realpathSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';
import {spawnSync} from 'node:child_process';
assert.equal(process.argv.length,3);
const compiler=realpathSync(process.argv[2]);
const values=[-1n,0n,1n,2n,50n,100n,101n,4194304n,4194305n,2147483647n,2147483648n];
const budget=(u,n,b)=>b>0n&&b<=2147483647n&&u>=0n&&n>0n&&u+n<=b;
const iou=(a,b,i,t)=>a>0n&&a<=4194304n&&b>0n&&b<=4194304n&&i>=0n&&i<=a&&i<=b&&t>=0n&&t<=100n&&i*100n>(a+b-i)*t;
const cases=[];
for(const b of values)for(const u of [-1n,0n,b-1n,b,b+1n])for(const n of [0n,1n,b,b+1n])cases.push(['budget',[u,n,b],budget(u,n,b)]);
for(const a of [1n,2n,4194304n,4194305n])for(const b of [1n,2n,4194304n])for(const i of [-1n,0n,1n,a,b])for(const t of [0n,50n,100n,101n])cases.push(['overlap',[a,b,i,t],iou(a,b,i,t)]);
assert.equal(cases.length,460);
const helpers=`fnc budget(int u,int n,int b):int {
 if b < 1 then return 0; fi
 if b > 2147483647 then return 0; fi
 if u < 0 then return 0; fi
 if u > b then return 0; fi
 if n < 1 then return 0; fi
 if n <= b-u then return 1; fi
 return 0;
}
fnc overlap(int a,int b,int i,int t):int {
 if a < 1 then return 0; fi
 if a > 4194304 then return 0; fi
 if b < 1 then return 0; fi
 if b > 4194304 then return 0; fi
 if i < 0 then return 0; fi
 if i > a then return 0; fi
 if i > b then return 0; fi
 if t < 0 then return 0; fi
 if t > 100 then return 0; fi
 if i*100 > (a+b-i)*t then return 1; fi
 return 0;
}
`;
const dir=mkdtempSync(join(tmpdir(),'atto-vision-wasm-'));
let seq=0;
function execute(batch,wrong=false){
 const input=join(dir,'guest-'+seq+'.atto'),output=join(dir,'guest-'+seq++ +'.wasm');
 const body=batch.map(([name,args,expected],i)=>'if '+name+'('+args.join(',')+') neq '+(Number(expected)^(wrong&&i===0?1:0))+' then return 17; fi').join('\n');
 writeFileSync(input,helpers+'pub fnc main():int {\n'+body+'\nreturn 0;\n}\n');
 const r=spawnSync(compiler,[input,'-o',output],{encoding:'utf8',timeout:30000});
 assert.ifError(r.error);assert.equal(r.signal,null);assert.equal(r.status,0,r.stderr);
 const bytes=readFileSync(output);assert.ok(WebAssembly.validate(bytes));
 const mod=new WebAssembly.Module(bytes);assert.deepEqual(WebAssembly.Module.imports(mod),[]);
 const g=new WebAssembly.Instance(mod,{});assert.equal(g.exports.main(),wrong?17n:0n);assert.equal(g.exports.panic_code.value,0);
}
try{execute([['budget',[0n,1n,1n],true]],true);for(let i=0;i<cases.length;i+=4)execute(cases.slice(i,i+4));console.log('RUST_WASM_VISION_SCALAR_PASS cases=460 wrong_oracle=1');}finally{rmSync(dir,{recursive:true,force:true});}
