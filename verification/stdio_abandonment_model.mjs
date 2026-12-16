// Bounded serialized owner-lane model, not Rust refinement or guest proof.
function verify(){
  // Model one channel record, fixed reservation capacity, one submission per owner.
  const run=(n,cap,mutant="")=>{
    const initial={p:Array(n).fill("new"),ret:Array(n).fill(false),out:Array(n).fill("-"),dead:Array(n).fill(false),buf:[-1],wait:[],q:[],accepted:[],delivered:[],closed:false};
    const key=s=>JSON.stringify(s),copy=s=>JSON.parse(key(s));
    const publish=(s,i)=>{if(s.p[i]==="live"&&s.out[i]!=="-"&&s.ret[i]&&(!s.dead[i]||mutant==="dead-ready")){s.p[i]="ready";s.q.push(i);}};
    const promote=s=>{if(!s.closed&&!s.buf.length&&s.wait.length){let i=s.wait.shift();s.buf.push(i);s.accepted.push(i);s.out[i]="ok";publish(s,i);}};
    const edges=s=>{
      const e=[];const add=(label,f)=>{let t=copy(s);f(t);e.push([label,t]);};
      for(let i=0;i<n;i++){
        if(s.p[i]==="new"&&!s.closed){
          if(!s.buf.length&&!s.wait.length)add("immediate "+i,t=>{t.p[i]="done";t.out[i]="ok";t.accepted.push(i);t.buf.push(i);});
          else if(s.p.filter(x=>["live","ready","abandoned"].includes(x)).length<cap)add("park "+i,t=>{t.p[i]="live";t.wait.push(i);});
        }
        if(["live","ready"].includes(s.p[i])&&!s.dead[i])add("abandon "+i,t=>{
          t.dead[i]=true;
          t.wait=t.wait.filter(j=>j!==i);
          if(mutant!=="keep-ready")t.q=t.q.filter(j=>j!==i);
          if(mutant==="retract"){t.buf=t.buf.filter(j=>j!==i);t.accepted=t.accepted.filter(j=>j!==i);}
          t.p[i]=t.ret[i]||mutant==="early-free"?"dead":"abandoned";promote(t);
        });
        if((s.p[i]==="live"||s.p[i]==="abandoned")&&!s.ret[i])add("retire "+i,t=>{t.ret[i]=true;if(t.dead[i]&&mutant!=="dead-ready")t.p[i]="dead";else{t.p[i]="live";publish(t,i);}});
        if(s.wait.includes(i))add("cancel "+i,t=>{t.wait=t.wait.filter(j=>j!==i);t.out[i]="cancel";publish(t,i);promote(t);});
      }
      if(s.buf.length)add("drain",t=>{let i=t.buf.shift();if(i>=0)t.delivered.push(i);promote(t);});
      if(!s.closed)add("seal",t=>{t.closed=true;for(const i of t.wait.splice(0)){t.out[i]="closed";publish(t,i);}});
      if(s.q.length)add("dispatch",t=>{const i=t.q.shift();t.p[i]="done";});
      return e;
    };
    const inv=s=>{
      if(s.p.filter(x=>["live","ready","abandoned"].includes(x)).length>cap)return "capacity";
      if(new Set(s.q).size!==s.q.length)return "duplicate ready";
      if(JSON.stringify(s.accepted)!==JSON.stringify([...s.delivered,...s.buf.filter(i=>i>=0)]))return "output conservation";
      for(let i=0;i<n;i++){
        if(s.q.includes(i)!==(s.p[i]==="ready"))return "queue ownership";
        if(s.p[i]==="ready"&&(!s.ret[i]||s.dead[i]||s.out[i]==="-"))return "unsafe publication";
        if(s.dead[i]&&s.p[i]!==(s.ret[i]?"dead":"abandoned"))return "abandonment retirement fence";
        if(s.wait.includes(i)!==(s.p[i]==="live"&&s.out[i]==="-"&&!s.dead[i]))return "wait ownership";
        if(s.accepted.includes(i)!==(s.out[i]==="ok"))return "admission monotonicity";
      }return null;
    };
    const todo=[[initial,[]]],seen=new Set([key(initial)]);let transitions=0;
    for(let j=0;j<todo.length;j++){
      const [s,trace]=todo[j],error=inv(s);if(error)return{error,trace,states:seen.size,transitions};
      for(const [op,t] of edges(s)){transitions++;if(s.accepted.some(i=>!t.accepted.includes(i)))return{error:"retracted accepted output",trace:[...trace,op],states:seen.size,transitions};const z=key(t);if(!seen.has(z)){seen.add(z);todo.push([t,[...trace,op]]);}}
    }return{states:seen.size,transitions};
  };
  const profiles=[];for(const n of [1,2,3])for(const cap of [1,2]){const r=run(n,cap);if(r.error)throw Error(JSON.stringify(r));profiles.push({n,cap,...r});}
  const controls=[];for(const mutant of ["early-free","keep-ready","retract","dead-ready"]){const r=run(2,2,mutant);if(!r.error)throw Error("undetected "+mutant);controls.push({mutant,...r});}
  return {profiles,controls};
}
console.log(JSON.stringify(verify(),null,2));
