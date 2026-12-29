// Abstract finite model: single-record channel, one submission per producer, serialized events.
// Not executable Rust refinement or guest evidence.
function verify(){
 function check(n,cap,mutant=""){
 const initial={p:Array(n).fill(0),ret:Array(n).fill(false),out:Array(n).fill(0),buf:[-1],pend:[],q:[],closed:0,active:false};
 const key=s=>JSON.stringify(s),copy=s=>JSON.parse(key(s));
 const publish=(s,i)=>{if(s.p[i]===1&&s.out[i]&&(s.ret[i]||mutant==="early")){s.p[i]=2;s.q.push(i);}};
 const settle=(s,i,o)=>{s.out[i]=o;if(mutant==="release"){s.p[i]=3;return;}publish(s,i);};
 const refill=s=>{if(!s.closed&&!s.buf.length&&s.pend.length){let i=s.pend.shift();s.buf.push(i);settle(s,i,1);}};
 const edges=s=>{
 const es=[];const add=(op,f)=>{let t=copy(s);f(t);es.push([op,t]);};
 for(let i=0;i<n;i++){
 if(!s.p[i]&&!s.closed){
 if(!s.buf.length&&!s.pend.length)add("immediate "+i,t=>{t.p[i]=3;t.out[i]=1;t.buf.push(i);});
 else if(s.p.filter(x=>x===1||x===2).length<cap)add("park "+i,t=>{t.p[i]=1;t.pend.push(i);});
 }
 if(s.p[i]===1&&!s.ret[i])add("retire "+i,t=>{t.ret[i]=true;publish(t,i);});
 if(s.pend.includes(i))add("cancel "+i,t=>{t.pend.splice(t.pend.indexOf(i),1);settle(t,i,2);refill(t);});
 if(mutant==="cancel-committed"&&s.p[i]===1&&s.out[i]===1)add("late cancel "+i,t=>{t.out[i]=2;publish(t,i);});
 }
 if(s.buf.length&&!s.active&&s.closed!==2)add("take",t=>t.active=true);
 if(s.active)add("finish",t=>{t.active=false;t.buf.shift();refill(t);});
 if(!s.closed)add("seal",t=>{t.closed=1;for(let i of t.pend.splice(0))settle(t,i,3);});
 if(s.closed!==2)add("abort",t=>{t.closed=2;if(!t.active)t.buf=[];for(let i of t.pend.splice(0))settle(t,i,4);});
 if(s.q.length)add("dispatch",t=>{let i=t.q.shift();t.p[i]=3;});
 return es;
 };
 const invariant=s=>{
 if(s.p.filter(x=>x===1||x===2).length>cap)return "credit capacity";
 if(s.q.length>cap||new Set(s.q).size!==s.q.length)return "queue capacity";
 if(s.active&&!s.buf.length)return "active ownership";
 for(let i=0;i<n;i++){
 if(s.pend.includes(i)!==(s.p[i]===1&&!s.out[i]))return "channel waiter ownership";
 if(s.q.includes(i)!==(s.p[i]===2))return "ready ownership";
 if(s.p[i]===2&&(!s.ret[i]||!s.out[i]))return "early publication";
 if(s.p[i]===1&&s.ret[i]&&s.out[i])return "lost publication";
 if(s.buf.includes(i)&&s.out[i]!==1)return "admission monotonicity";
 }return null;};
 const todo=[[initial,[]]],seen=new Set([key(initial)]);let transitions=0;
 for(let j=0;j<todo.length;j++){
 const [s,trace]=todo[j],err=invariant(s);if(err)return{error:err,trace,states:seen.size,transitions};
 for(const [op,t]of edges(s)){transitions++;if(s.p.some((p,i)=>(p===1||p===2)&&t.p[i]===3&&op!=="dispatch"))return{error:"credit released before dispatch",trace:[...trace,op],states:seen.size,transitions};const z=key(t);if(!seen.has(z)){seen.add(z);todo.push([t,[...trace,op]]);}}
 }
 return{states:seen.size,transitions};
 }
 const profiles=[];for(const n of [1,2,3])for(const c of [1,2]){const r=check(n,c);if(r.error)throw Error(JSON.stringify(r));profiles.push({n,c,...r});}
 const controls=[];for(const m of ["early","release","cancel-committed"]){const r=check(2,2,m);if(!r.error)throw Error("undetected "+m);controls.push({mutant:m,...r});}
 return{profiles,controls};
}
console.log(JSON.stringify(verify(),null,2));
