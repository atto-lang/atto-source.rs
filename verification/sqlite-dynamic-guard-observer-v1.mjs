import {readFileSync} from 'node:fs';
const bytes=readFileSync(process.argv[2]),memory=new WebAssembly.Memory({initial:1,maximum:2});
let calls=0,seen;
const {main}=new WebAssembly.Instance(new WebAssembly.Module(bytes),{host:{memory,put:(...a)=>{calls++;seen=a[5];return 77;}}}).exports;
const max=(1n<<63n)-1n,min=-(1n<<63n);
let cases=[min,min+1n,-2n,-1n,0n,1n,63n,64n,127n,128n,max-1n,max];
let state=0x37f12ab4d893e01n;
for(let i=0;i<8192;i++){
 state=BigInt.asUintN(64,state*6364136223846793005n+1442695040888963407n);
 cases.push(BigInt.asIntN(64,state));
}
let failures=0;
for(const n of cases){
 calls=0;seen=undefined;
 const valid=n>=0n&&n<max;
 const status=main(n);
 if(status!==(valid?77:7)||calls!==(valid?1:0)||(valid&&seen!==n)){
  if(failures++===0)console.log('GUARD_MISMATCH',n.toString(),status,calls,String(seen));
 }
}
console.log('GUARD_CASES',cases.length,'failures',failures);
if(failures)process.exitCode=9;
