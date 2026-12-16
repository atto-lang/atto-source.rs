//! Bounded host policy substrate. Not guest lowering or scheduler integration.
//! The authoritative select coordinator must serialize policy and channel commit.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub rate: i64,
    pub period: i64,
    pub burst: i64,
    pub cooldown: i64,
    pub limit: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deadline {
    Ready(i64),
    Future(i64),
    Exhausted,
    OutOfRange,
    Invalid,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidConfig;

pub struct ReadyPolicy<const N: usize> {
    cfg: Config,
    history: [i64; N],
    head: usize,
    size: usize,
    credit: i64,
    last: Option<i64>,
    count: i64,
}
impl<const N: usize> ReadyPolicy<N> {
    pub fn new(cfg: Config) -> Result<Self, InvalidConfig> {
        if N == 0 || N > 1_000_000 || cfg.rate < 0 || cfg.rate as u64 > N as u64
            || cfg.period < 0 || cfg.burst < 0 || cfg.cooldown < 0 || cfg.limit < 0
            || (cfg.rate == 0 && (cfg.period != 0 || cfg.burst != 0))
            || (cfg.rate > 0 && (cfg.period == 0 || cfg.burst > cfg.rate))
        {
            return Err(InvalidConfig);
        }
        let credit = cfg.burst.checked_mul(cfg.period).ok_or(InvalidConfig)?;
        Ok(Self { cfg, history: [0; N], head: 0, size: 0, credit, last: None, count: 0 })
    }
    fn expired(&self, now: i64) -> usize {
        let mut n = 0;
        while n < self.size && now - self.history[(self.head + n) % N] >= self.cfg.period {
            n += 1;
        }
        n
    }
    fn available(&self, now: i64) -> i64 {
        if self.cfg.burst == 0 { return 0; }
        let cap = self.cfg.burst * self.cfg.period;
        let gap = cap - self.credit;
        let threshold = gap / self.cfg.rate + i64::from(gap % self.cfg.rate != 0);
        let delta = now - self.last.unwrap_or(0);
        if delta >= threshold { cap } else { self.credit + self.cfg.rate * delta }
    }
    /// Read-only prediction for a fixed policy snapshot, not a reservation.
    pub fn next_eligible(&self, now: i64) -> Deadline {
        if now < 0 || self.last.is_some_and(|last| now < last) { return Deadline::Invalid; }
        if self.cfg.limit != 0 && self.count >= self.cfg.limit { return Deadline::Exhausted; }
        let mut delay = 0;
        if let Some(last) = self.last { delay = delay.max(self.cfg.cooldown - (now - last)); }
        if self.cfg.rate != 0 && self.size - self.expired(now) >= self.cfg.rate as usize {
            delay = delay.max(self.cfg.period - (now - self.history[self.head]));
        }
        if self.cfg.burst != 0 {
            let missing = self.cfg.period - self.available(now);
            if missing > 0 {
                delay = delay.max(missing / self.cfg.rate + i64::from(missing % self.cfg.rate != 0));
            }
        }
        match now.checked_add(delay) {
            None => Deadline::OutOfRange,
            Some(t) if t == now => Deadline::Ready(t),
            Some(t) => Deadline::Future(t),
        }
    }
    /// Must run only inside the authoritative selection commit boundary.
    pub fn try_commit(&mut self, now: i64, authorized: bool) -> bool {
        if !authorized || self.next_eligible(now) != Deadline::Ready(now) { return false; }
        if self.cfg.rate != 0 {
            let n = self.expired(now);
            self.head = (self.head + n) % N;
            self.size -= n;
            self.history[(self.head + self.size) % N] = now;
            self.size += 1;
        }
        if self.cfg.burst != 0 { self.credit = self.available(now) - self.cfg.period; }
        if self.cfg.limit != 0 { self.count += 1; }
        self.last = Some(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Oracle {
        cfg: Config,
        times: Vec<i64>,
        now: i64,
        credit: i64,
    }
    impl Oracle {
        fn ready_at(&self, t: i64) -> bool {
            (self.cfg.limit == 0 || self.times.len() < self.cfg.limit as usize)
                && self.times.last().map_or(true, |last| t - *last >= self.cfg.cooldown)
                && (self.cfg.rate == 0 || self.times.iter().filter(|&&x| t - x < self.cfg.period).count() < self.cfg.rate as usize)
                && (self.cfg.burst == 0 || (self.credit + self.cfg.rate * (t-self.now)).min(self.cfg.burst*self.cfg.period) >= self.cfg.period)
        }
        fn expected(&self) -> Deadline {
            if self.cfg.limit != 0 && self.times.len() >= self.cfg.limit as usize { return Deadline::Exhausted; }
            let t = (self.now..=self.now+8).find(|&t| self.ready_at(t)).expect("small domain deadline");
            if t == self.now { Deadline::Ready(t) } else { Deadline::Future(t) }
        }
        fn tick(&mut self) {
            self.now += 1;
            if self.cfg.burst != 0 { self.credit = (self.credit+self.cfg.rate).min(self.cfg.burst*self.cfg.period); }
        }
        fn commit(&mut self) {
            self.times.push(self.now);
            if self.cfg.burst != 0 { self.credit -= self.cfg.period; }
        }
    }
    #[test]
    fn shared_deadline_corpus() {
        let mut traces = 0;
        let mut transitions = 0;
        for rate in 0..=3 {
            for period in (if rate == 0 {0} else {1})..=(if rate == 0 {0} else {4}) {
                for burst in 0..=rate {
                    for cooldown in 0..=2 {
                        for limit in 0..=2 {
                            let cfg = Config {rate, period, burst, cooldown, limit};
                            for seq in 0..729 {
                                let mut state = ReadyPolicy::<3>::new(cfg).unwrap();
                                let mut reference = Oracle {cfg, times: Vec::new(), now: 0, credit: burst*period};
                                let mut digits = seq;
                                for _ in 0..6 {
                                    assert_eq!(state.next_eligible(reference.now), reference.expected());
                                    match digits % 3 {
                                        0 => reference.tick(),
                                        1 => {
                                            let expected = reference.ready_at(reference.now);
                                            assert_eq!(state.try_commit(reference.now,true),expected);
                                            if expected { reference.commit(); }
                                        }
                                        _ => assert!(!state.try_commit(reference.now,false)),
                                    }
                                    assert_eq!(state.next_eligible(reference.now),reference.expected());
                                    digits /= 3;
                                    transitions += 1;
                                }
                                traces += 1;
                            }
                        }
                    }
                }
            }
        }
        assert_eq!((traces, transitions), (242757,1456542));
    }
    #[test]
    fn signed_i64_boundaries() {
        let m=i64::MAX;
        let mut s=ReadyPolicy::<1>::new(Config{rate:1,period:2,burst:0,cooldown:0,limit:0}).unwrap();
        assert!(s.try_commit(m-1,true));
        assert_eq!(s.next_eligible(m),Deadline::OutOfRange);
        assert_eq!(s.next_eligible(m-2),Deadline::Invalid);
        let mut exact=ReadyPolicy::<1>::new(Config{rate:1,period:1,burst:0,cooldown:0,limit:0}).unwrap();
        assert!(exact.try_commit(m-1,true));
        assert_eq!(exact.next_eligible(m-1),Deadline::Future(m));
        assert_eq!(exact.next_eligible(m),Deadline::Ready(m));
        let mut huge=ReadyPolicy::<3>::new(Config{rate:3,period:m/2,burst:2,cooldown:0,limit:0}).unwrap();
        assert!(huge.try_commit(0,true)&&huge.try_commit(0,true)&&huge.try_commit(m,true));
        assert!(ReadyPolicy::<3>::new(Config{rate:3,period:m,burst:2,cooldown:0,limit:0}).is_err());
        let mut once=ReadyPolicy::<1>::new(Config{rate:0,period:0,burst:0,cooldown:0,limit:1}).unwrap();
        assert!(!once.try_commit(0,false)&&once.try_commit(0,true));
        assert_eq!(once.next_eligible(m),Deadline::Exhausted);
    }
}
