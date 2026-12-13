// SOURCE_FREE_MODEL_ONLY: two fixed context slots, one scalar registration per context, bounded generations.
// Linearized safe-point cancellation. No recover, nested frames, host pinning, actual scheduler, or compiler refinement.
function verifyDurableFrame() {
  const assert=(x,m)=>{if(!x)throw Error(m)};
  const blank=g=>({g,p:"free",capture:0,active:false,invoked:0,kind:"",result:0});
  const initial=[blank(0),blank(0)];
  const key=s=>JSON.stringify(s), q=[initial], seen=new Set([key(initial)]);
  const ops=["admit","register","suspend","resume","return","cancel","fail","invoke","finish","release"];
  const value=(i,g)=>100*(i+1)+g;
  function step(s,i,g,op) {
    const x=s[i], n={...x};
    if(g!==x.g)return null;
    if(op==="admit") {
      if(x.p!=="free"||g===2)return null;
      Object.assign(n,blank(g+1),{p:"running"});
    } else if(op==="register") {
      if(x.p!=="running"||x.capture!==0)return null;
      n.capture=value(i,g);n.active=true;
    } else if(op==="suspend") {
      if(x.p!=="running")return null;n.p="parked";
    } else if(op==="resume") {
      if(x.p!=="parked")return null;n.p="running";
    } else if(["return","cancel","fail"].includes(op)) {
      if(x.p!=="running"&&!(op==="cancel"&&x.p==="parked"))return null;
      n.p="draining";n.kind=op;n.result=op==="return"?42:0;
    } else if(op==="invoke") {
      if(x.p!=="draining"||!x.active)return null;
      n.active=false;n.invoked++;
    } else if(op==="finish") {
      if(x.p!=="draining"||x.active)return null;
      n.p="done";n.capture=0;
    } else if(op==="release") {
      if(x.p!=="done")return null;Object.assign(n,blank(g));
    } else throw Error("bad op");
    const out=s.slice();out[i]=n;return out;
  }
  function check(s) {
    for(let i=0;i<2;i++){
      const x=s[i];
      assert(x.invoked<=1,"duplicate cleanup");
      assert(!x.active||x.capture===value(i,x.g),"active capture corrupted");
      assert(x.capture===0||x.capture===value(i,x.g),"foreign capture");
      assert(!["free","done"].includes(x.p)||(!x.active&&x.capture===0),"retired live capture");
      assert(x.kind==="return"?x.result===42:x.result===0,"result changed");
      assert(!x.invoked||!x.active,"consumed registration still active");
    }
  }
  let attempts=0,accepted=0,denied=0,suspension=0;
  for(let k=0;k<q.length;k++){
    const s=q[k];check(s);
    for(let i=0;i<2;i++)for(let g=0;g<=2;g++)for(const op of ops){
      attempts++;const t=step(s,i,g,op);
      if(!t){denied++;continue}
      accepted++;check(t);const x=s[i],n=t[i];
      assert(key(s[1-i])===key(t[1-i]),"sibling mutation");
      assert(g===x.g,"stale generation");
      if(op==="suspend"||op==="resume"){
        assert(x.capture===n.capture&&x.active===n.active&&x.invoked===n.invoked,"suspension lost capture");suspension++;
      }
      if(op==="finish")assert(!x.active&&(!x.capture||x.invoked===1),"cleanup omitted");
      if(op==="release")assert(x.p==="done","early reclamation");
      if(op==="invoke")assert(n.result===x.result&&n.kind===x.kind&&n.invoked===1,"unwind mutated result");
      const h=key(t);if(!seen.has(h)){seen.add(h);q.push(t)}
    }
  }
  let controls=0,s=step(initial,0,0,"admit");
  s=step(s,0,1,"register");s=step(s,0,1,"suspend");
  function reject(op,g=1){assert(step(s,0,g,op)===null,"negative "+op);controls++}
  reject("release");reject("invoke");reject("resume",0);
  s=step(s,0,1,"cancel");reject("finish");reject("resume");
  s=step(s,0,1,"invoke");reject("invoke");
  s=step(s,0,1,"finish");s=step(s,0,1,"release");s=step(s,0,1,"admit");
  reject("register"); // old generation
  return {states:seen.size,attempts,accepted,denied,suspend_resume_transitions:suspension,negative_controls:controls};
}
console.log(JSON.stringify(verifyDurableFrame()));
