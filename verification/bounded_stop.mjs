// Exhaustive bounded STOP aggregate model; not production scheduler refinement.
import assert from 'node:assert/strict';

function* compositions(total, count) {
  if (count === 1) { yield [total]; return; }
  for (let first = 0; first <= total; first++) {
    for (const rest of compositions(total - first, count - 1)) yield [first, ...rest];
  }
}
function valid(s, accepted, capacity, carriers) {
  const [q,r,d,o,done,retired,w,p,returned] = s;
  return Math.min(q,r,d,o,done,retired,w,p) >= 0 && q <= capacity && w <= carriers && r+p <= w
    && q+r+d+o+done+retired === accepted && (!returned || (q === 0 && d === 0));
}
function rank([q,r,d,o,,,w,p,returned]) { return 2*q+r+d+o+w+p+Number(!returned); }
function physical([q,r,d,o,,,w,p]) { return q+r+d+o+w+p === 0; }
function* successors([q,r,d,o,done,retired,w,p,returned]) {
  if (q && p) yield ['claim',[q-1,r+1,d,o,done,retired,w,p-1,returned]];
  if (q && !returned) yield ['remove-own',[q-1,r,d+1,o,done,retired,w,p,returned]];
  if (q) yield ['remove-other',[q-1,r,d,o+1,done,retired,w,p,returned]];
  if (d) yield ['settle-own',[q,r,d-1,o,done,retired+1,w,p,returned]];
  if (o) yield ['settle-other',[q,r,d,o-1,done,retired+1,w,p,returned]];
  if (r) yield ['finish',[q,r-1,d,o,done+1,retired,w,p,returned]];
  if (p) yield ['abandon',[q,r,d,o,done,retired,w,p-1,returned]];
  if (w > r+p) yield ['exit',[q,r,d,o,done,retired,w-1,p,returned]];
  if (!returned && q === 0 && d === 0) yield ['return-own',[q,r,d,o,done,retired,w,p,true]];
}
function require(condition, label, s, t = null) {
  if (!condition) throw new Error(JSON.stringify([label,s,t]));
}
const counts = {states:0, transitions:0, 'returned-not-physical':0};
const kinds = {};
for (let accepted=0; accepted<=8; accepted++) {
  for (let capacity=1; capacity<=4; capacity++) {
    for (let carriers=1; carriers<=4; carriers++) {
      for (const tasks of compositions(accepted,6)) {
        const [q,r] = tasks;
        if (q > capacity) continue;
        for (let w=r; w<=carriers; w++) {
          for (let p=0; p<=w-r; p++) {
            for (const returned of [false,true]) {
              const s = [...tasks,w,p,returned];
              if (!valid(s,accepted,capacity,carriers)) continue;
              counts.states++;
              const rs=rank(s), edges=[...successors(s)];
              require(rs>=0,'nonnegative',s);
              require(Boolean(edges.length)===(rs>0),'progress iff positive rank',s);
              require((rs===0)===(physical(s)&&returned),'terminal rank',s);
              require(!physical(s)||s[4]+s[5]===accepted,'physical conservation',s);
              if (returned&&!physical(s)) counts['returned-not-physical']++;
              for (const [name,t] of edges) {
                counts.transitions++;
                kinds[name]=(kinds[name]??0)+1;
                require(valid(t,accepted,capacity,carriers),'invariant',s,t);
                require(rank(t)<rs,'strict decrease',s,t);
                require(!physical(s)||physical(t),'physical stable',s,t);
                require(!returned||t[8],'return stable',s,t);
                require(t[0]<=q,'no late publication',s,t);
              }
            }
          }
        }
      }
    }
  }
}
assert.deepEqual(counts,{states:255826,transitions:995310,'returned-not-physical':35716});
// Pin each transition census from the original exact-source explorer as well.
assert.deepEqual(kinds,{'return-own':36436,exit:139218,abandon:139218,'settle-other':162303,
  'settle-own':136383,finish:88818,'remove-own':114974,'remove-other':114974,claim:62986});
console.log(JSON.stringify(counts));
console.log(JSON.stringify(kinds));
console.log('PASS: all 9 transition types covered');
