import assert from 'node:assert/strict';

const RUNNING = 0;
const PARKING = 1;
const PARKED = 2;
const RUNNABLE = 3;

/** Exhaust all scheduler interleavings of the worker and producer atomics. */
function explore({ brokenProducer, workerRescue }) {
  const start = { state: RUNNING, ready: false, workerPc: 0, producerPc: 0, producerSeen: -1 };
  const key = (s) => [s.state, Number(s.ready), s.workerPc, s.producerPc, s.producerSeen].join(':');
  const queue = [start];
  const visited = new Set([key(start)]);
  const bad = [];
  let transitions = 0;

  function enqueue(s) {
    const k = key(s);
    if (!visited.has(k)) {
      visited.add(k);
      queue.push(s);
    }
  }

  for (let cursor = 0; cursor < queue.length; cursor += 1) {
    const s = queue[cursor];
    if (s.workerPc === 3 && s.producerPc === 3) {
      if (s.ready && s.state !== RUNNABLE) bad.push(s);
      continue;
    }

    if (s.workerPc < 3) {
      const w = { ...s };
      if (w.workerPc === 0) {
        if (w.state === RUNNING) {
          w.state = PARKING;
          w.workerPc = 1;
        } else {
          w.workerPc = 3;
        }
      } else if (w.workerPc === 1) {
        if (w.state === PARKING) {
          w.state = PARKED;
          w.workerPc = workerRescue ? 2 : 3;
        } else {
          w.workerPc = 3;
        }
      } else if (w.workerPc === 2) {
        // Optional worker-side ready recheck demonstrates how it masks the mutant.
        if (w.ready && w.state === PARKED) w.state = RUNNABLE;
        w.workerPc = 3;
      }
      transitions += 1;
      enqueue(w);
    }

    if (s.producerPc < 3) {
      const p = { ...s };
      if (p.producerPc === 0) {
        p.ready = true;
        p.producerPc = 1;
      } else if (p.producerPc === 1) {
        p.producerSeen = p.state;
        p.producerPc = 2;
      } else {
        const seen = p.producerSeen;
        if (seen === RUNNING || seen === PARKED) {
          if (p.state === seen) {
            p.state = RUNNABLE;
            p.producerPc = 3;
          } else {
            p.producerPc = 1;
          }
        } else if (seen === PARKING && !brokenProducer) {
          if (p.state === PARKING) {
            p.state = RUNNABLE;
            p.producerPc = 3;
          } else {
            p.producerPc = 1;
          }
        } else if (seen === PARKING || seen === RUNNABLE) {
          p.producerPc = 3;
        } else {
          throw new Error(`invalid observed scheduler state ${seen}`);
        }
      }
      transitions += 1;
      enqueue(p);
    }
  }

  return { states: visited.size, transitions, bad };
}

const correct = explore({ brokenProducer: false, workerRescue: false });
const broken = explore({ brokenProducer: true, workerRescue: false });
const masked = explore({ brokenProducer: true, workerRescue: true });

assert.equal(correct.bad.length, 0, 'correct producer handshake must not lose wakeups');
assert.ok(broken.bad.length > 0, 'broken PARKING transition must expose a lost wakeup');
assert.equal(masked.bad.length, 0, 'worker rescue would mask the broken producer mutant');

console.log(`PARK_HANDSHAKE_INTERLEAVINGS_PASS states=${correct.states + broken.states + masked.states} transitions=${correct.transitions + broken.transitions + masked.transitions}`);
console.log(`CORRECT bad=${correct.bad.length}; BROKEN bad=${broken.bad.length}; BROKEN_WITH_RESCUE bad=${masked.bad.length}`);
