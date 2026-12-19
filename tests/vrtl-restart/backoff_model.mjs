// Host-only candidate scalar refinement; not a compiled Atto result.
function verifyBackoff(){
 const max=(1n<<63n)-1n,alphabet=[-(1n<<63n),-4n,-3n,-2n,-1n,0n,1n,2n,3n,4n,64n,max];
 function oracle(attempt,cmd){
   if(cmd===-1n)return [attempt,2n**BigInt(attempt+1)];
   if(cmd===-2n)return [0,0n];
   if(cmd<0n||cmd>3n)return [attempt,-4n];
   const raw=2n**BigInt(attempt+1)+cmd;
   return [Math.min(attempt+1,5),raw>64n?64n:raw];
 }
 function candidate(base,cmd,mut="normal"){
   if(cmd===-1n)return [base,-1n===cmd&&mut==="read-mutates"?0n:base];
   if(cmd===-2n)return [mut==="lost-reset"?base:2n,0n];
   if(cmd<0n||cmd>3n)return [mut==="invalid-advances"?base*2n:base,-4n];
   const raw=base+cmd,delay=raw>64n&&mut!=="uncapped-delay"?64n:raw;
   return [base<64n||mut==="uncapped-growth"?base+base:base,delay];
 }
 const q=[0],seen=new Set(q),mutants={"read-mutates":0,"lost-reset":0,"invalid-advances":0,"uncapped-delay":0,"uncapped-growth":0};
 let transitions=0;
 for(let i=0;i<q.length;i++){
   const a=q[i],base=2n**BigInt(a+1);
   for(const cmd of alphabet){
     const [na,out]=oracle(a,cmd),[nb,got]=candidate(base,cmd);
     if(got!==out||nb!==2n**BigInt(na+1)||nb<2n||nb>64n)throw Error("refinement");
     if(cmd>=0n&&cmd<=3n&&(got<base||got>64n||got-base>3n))throw Error("delay invariant");
     if((cmd===-1n||cmd< -2n||cmd>3n)&&nb!==base)throw Error("invalid or query mutates");
     transitions++;
     for(const m of Object.keys(mutants)){const [b,o]=candidate(base,cmd,m);if(b!==nb||o!==got)mutants[m]++;}
     if(!seen.has(na)){seen.add(na);q.push(na);}
   }
 }
 if(Object.values(mutants).some(v=>!v))throw Error("missing mutant witness");
 const traces=[[0n,1n,2n,3n,0n,3n,3n,-1n,-2n,-1n,3n],[3n,3n,3n,3n,3n,3n,3n,4n,-4n,max,-1n,-2n,0n]];
 let seed=0x637df41a;
 for(let i=0;i<12;i++){const a=[];for(let j=0;j<24;j++){seed=(Math.imul(seed,1664525)+1013904223)>>>0;a.push(alphabet[(seed>>>16)%alphabet.length]);}traces.push(a);}
 const vectors=traces.map(mail=>{let a=0;const out=[];for(const cmd of mail){const [n,o]=oracle(a,cmd);a=n;out.push(String(o));}return {mail:mail.map(String),out};});
 return {states:q.length,transitions,mutants,vectors};
}
const r=verifyBackoff();
console.log(JSON.stringify({states:r.states,transitions:r.transitions,mutants:r.mutants,guestMessages:r.vectors.reduce((n,v)=>n+v.mail.length,0)}));
