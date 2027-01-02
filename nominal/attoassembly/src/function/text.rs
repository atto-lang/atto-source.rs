//! Strings: where they are written, found again and given back.
//!
//! New strings go behind all others in the memory of the turn, and nothing is given back at once. Instead every loop ends its
//! round with a look at how much it took since it began. If that is much, it moves the strings that are still wanted down to
//! where the first round began. They can only be in locals that the loop changes, in the state and in the reply, because all
//! else either was there before the loop or ends with the round.
//!
//! The words of strings in the state are changed when a turn first looks at them, so that in between they mean the same as
//! any other, and back at its end.
use super::*;

/// What a loop needs to give memory back.
pub(super) struct Round {
    /// Holds how much was in use before the loop.
    mark: usize,
    /// Where the code of the loop begins.
    at: usize,
    /// Whether anything took memory before.
    took: bool,
    /// Locals of the source that had a value before.
    homes: BTreeSet<usize>,
}

/// Something that holds the word of a string.
#[derive(Clone, Copy)]
enum Place {
    Local(usize),
    State(usize),
}

fn number(value: i64) -> Value {
    Value::constant(Type::I64, value)
}

fn wide(op: u8, one: Value, other: Value) -> Value {
    Value::apply(&[one, other], Type::I64, |code| code.op(op))
}

fn beginning(text: Value) -> Value {
    wide(AND64, text, number(LOW))
}

fn length(text: Value) -> Value {
    wide(SHR64_UNSIGNED, text, number(32))
}

/// How much memory is in use.
fn used() -> Value {
    let mut code = Code::default();
    code.op(USED);
    Value::of(code, Type::I64)
}

impl Writer<'_, '_> {
    /// Whether nothing of the actor runs before or after this in a turn.
    pub(super) fn is_turn(&self) -> bool {
        matches!(self.callee, Callee::Hook(_) | Callee::Start(_) | Callee::Receive(_))
    }

    /// The bytes as constants, eight at once. All new memory is zero, so the last ones may be too many.
    pub(super) fn literal(&mut self, text: &str) -> Step<Value> {
        self.module.text()?;
        if text.is_empty() {
            return Ok(number(0));
        }
        self.takes = true;
        let words: Vec<i64> = (text.as_bytes().chunks(8))
            .map(|bytes| bytes.iter().rev().fold(0, |word, byte| word << 8 | i64::from(*byte)))
            .collect();
        let mut out = Value::apply(&[number(text.len() as i64)], Type::I64, |code| code.op(TAKE));
        for (at, word) in words.iter().enumerate() {
            let below = 8 * (words.len() - at) as i64;
            out.code.append(&wide(SUB64, used(), number(below)).code);
            out.code.constant(Type::I64, *word);
            out.code.op(STORE64);
        }
        out.height = 4;
        Ok(wide(OR64, out, number((text.len() as i64) << 32)))
    }

    /// Calls one of the functions for strings.
    fn routine(&mut self, routine: Routine, operands: &[Value]) -> Step<Value> {
        self.module.text()?;
        let function = self.module.function(Callee::Text(routine))?;
        Ok(self.called(function, operands))
    }

    pub(super) fn text_routine(&mut self, routine: Routine, operands: &[&Source], kept: &mut Vec<usize>) -> Step<Value> {
        let wanted = if routine == Routine::FromBool { Type::I32 } else { Type::I64 };
        let sources: Vec<_> = operands.iter().map(|operand| (*operand, Some(wanted))).collect();
        let values = self.operands(&sources, kept)?;
        self.routine(routine, &values)
    }

    /// The strings of the message have to be in its tail. Everything else relies on that.
    pub(super) fn check_texts(&mut self) -> Step<()> {
        let (inputs, mut wrong) = (self.inputs, None);
        for word in (0..inputs.words.len()).filter(|word| inputs.words[*word] == Ty::Text) {
            let mut code = Code::default();
            code.op(TAIL);
            let outside = self.routine(Routine::Outside, &[self.word(word), Value::of(code, Type::I64)])?;
            wrong = Some(match wrong {
                Some(wrong) => Value::apply(&[wrong, outside], Type::I32, |code| code.op(OR)),
                None => outside,
            });
        }
        let Some(wrong) = wrong else { return Ok(()) };
        let fail = |writer: &mut Self| {
            writer.code.op(FAIL);
            Ok(())
        };
        self.when(wrong, fail, |_| Ok(()))
    }

    // The state.

    pub(super) fn kept_word(&self, word: usize) -> Value {
        let mut code = Code::default();
        code.kept(KEPT_GET, word);
        let value = Value::of(code, Type::I64);
        match self.module.state.get(word) {
            Some(cell) if cell.ty == Type::I32 => Value::apply(&[value], Type::I32, |code| code.op(NARROW)),
            _ => value,
        }
    }

    fn set_word(&mut self, word: usize, value: Value) {
        self.emit(&value);
        self.code.kept(KEPT_SET, word);
    }

    /// Gives a field of the state another value.
    pub(super) fn keep_word(&mut self, index: usize, value: Value) {
        let cell = self.module.state[index];
        self.set_word(index, widened(mixed(value, cell.first)));
        if cell.text {
            self.text_state = true;
            self.set_word(self.module.text_mark(), number(2));
        }
    }

    fn text_cells(&self) -> Vec<usize> {
        let cells = self.module.state.iter().enumerate();
        cells.filter(|(_, cell)| cell.text).map(|(at, _)| at).collect()
    }

    fn when(&mut self, condition: Value, yes: impl FnOnce(&mut Self) -> Step<()>, no: impl FnOnce(&mut Self) -> Step<()>) -> Step<()> {
        self.emit(&condition);
        self.enter()?;
        self.code.begin_if();
        yes(self)?;
        self.code.begin_else();
        no(self)?;
        self.code.end();
        self.blocks -= 1;
        Ok(())
    }

    fn mark_is(&self, state: i64) -> Value {
        let both = [self.kept_word(self.module.text_mark()), number(state)];
        Value::apply(&both, Type::I32, |code| code.op(EQ64))
    }

    /// Stores the reply and the state. Gives what the function returns, which has to be found before that.
    pub(super) fn end_turn(&mut self, mut results: Vec<Value>) -> Step<Vec<Value>> {
        let reply = self.module.reply.clone();
        let replies = matches!(self.callee, Callee::Receive(_)) && reply.has_text();
        if !replies && !self.text_state {
            return Ok(results);
        }
        for value in &mut results {
            if !value.stable {
                *value = self.keep(value, &mut Vec::new())?;
            }
        }
        if replies {
            let (mut all, _) = self.packed(results, 0, &reply, &mut Vec::new())?;
            let tail = all.split_off(all.len() - 2);
            self.emit(&Value::apply(&tail, Type::I64, |code| code.op(REPLY_TAIL)));
            results = all;
        }
        if self.text_state {
            self.end_state()?;
            let body = std::mem::take(&mut self.code);
            self.begin_state()?;
            self.code.append(&body);
        }
        Ok(results)
    }

    /// Takes the strings of the state to the memory of the turn, and gives those their first values that never had one.
    fn begin_state(&mut self) -> Step<()> {
        let base = self.base.expect("a local for it");
        let length = self.local(Type::I64)?;
        self.code.op(KEPT_TAIL);
        self.code.set(length);
        self.code.set(base);
        self.height = self.height.max(2);
        for cell in self.text_cells() {
            let moved = wide(ADD64, self.kept_word(cell), self.read(base));
            self.set_word(cell, moved);
        }
        let first = self.module.first_texts.clone();
        if first.is_empty() {
            return Ok(());
        }
        let never = self.mark_is(0);
        let give = |writer: &mut Self| {
            for (cell, text) in &first {
                let text = writer.literal(text)?;
                writer.keep_word(*cell, text);
            }
            Ok(())
        };
        self.when(never, give, |_| Ok(()))
    }

    fn end_state(&mut self) -> Step<()> {
        let (base, cells) = (self.base.expect("a local for it"), self.text_cells());
        let (mark, changed) = (self.module.text_mark(), self.mark_is(2));
        let store = |writer: &mut Self| {
            let texts = cells.iter().map(|cell| writer.kept_word(*cell)).collect();
            let (texts, [begin, length]) = writer.together(texts, &mut Vec::new())?;
            for (cell, text) in cells.iter().zip(texts) {
                writer.set_word(*cell, text);
            }
            writer.emit(&Value::apply(&[begin, length], Type::I64, |code| code.op(KEEP_TAIL)));
            writer.set_word(mark, number(1));
            Ok(())
        };
        let restore = |writer: &mut Self| {
            for cell in &cells {
                // An empty one may have moved to the very beginning.
                let moved = writer.routine(Routine::Slid, &[writer.kept_word(*cell), writer.read(base), writer.read(base)])?;
                writer.set_word(*cell, moved);
            }
            Ok(())
        };
        self.when(changed, store, restore)
    }

    // What leaves the turn.

    /// The same strings next to each other, as words that count from the first, and where they are and how long they are.
    fn together(&mut self, mut texts: Vec<Value>, all: &mut Vec<usize>) -> Step<(Vec<Value>, [Value; 2])> {
        if let [text] = texts.as_mut_slice() {
            // It is a block already.
            let text = self.repeatable(text.clone(), all)?;
            let size = wide(AND64, text.clone(), number(!LOW));
            return Ok((vec![size], [beginning(text.clone()), length(text)]));
        }
        let begin = self.keep(&used(), all)?;
        for text in &mut texts {
            let copy = self.routine(Routine::Moved, &[text.clone(), number(0)])?;
            *text = self.keep(&copy, all)?;
        }
        let size = self.keep(&wide(SUB64, used(), begin.clone()), all)?;
        for text in &mut texts {
            *text = self.routine(Routine::Slid, &[text.clone(), begin.clone(), begin.clone()])?;
        }
        Ok((texts, [begin, size]))
    }

    /// The operands of an instruction that wants the strings of its words behind them. The first `before` are no words.
    /// Also where the block begins, if there is one that nobody else uses.
    pub(super) fn packed(
        &mut self,
        mut values: Vec<Value>,
        before: usize,
        mail: &Mail,
        kept: &mut Vec<usize>,
    ) -> Step<(Vec<Value>, Option<Value>)> {
        let places: Vec<usize> = (0..mail.words.len())
            .filter(|word| mail.words[*word] == Ty::Text)
            .map(|word| word + before)
            .collect();
        // All of them are found in the order of the source.
        for value in &mut values[..=*places.last().expect("a string")] {
            if !value.stable {
                *value = self.keep(value, kept)?;
            }
        }
        let (texts, [begin, length]) = self.together(places.iter().map(|place| values[*place].clone()).collect(), kept)?;
        for (place, text) in places.iter().zip(texts) {
            values[*place] = text;
        }
        let own = (places.len() > 1).then(|| begin.clone());
        values.extend([begin, length]);
        Ok((values, own))
    }

    pub(super) fn release(&mut self, from: Option<Value>) {
        if let Some(from) = from {
            self.emit(&from);
            self.code.op(RELEASE);
        }
    }

    // Loops.

    pub(super) fn begin_round(&mut self) -> Step<Option<Round>> {
        if self.module.limits.is_none() {
            return Ok(None);
        }
        Ok(Some(Round {
            mark: self.local(Type::I64)?,
            at: self.code.bytes.len(),
            took: std::mem::take(&mut self.takes),
            homes: self.homes.keys().copied().collect(),
        }))
    }

    /// Comes last in the loop. Only now it is known whether the loop takes memory at all.
    pub(super) fn end_round(&mut self, round: Option<Round>, condition: Option<&Source>, code: &[&[Instruction]]) -> Step<()> {
        let Some(round) = round else { return Ok(()) };
        if self.takes {
            if let Some(places) = self.wanted(&round, condition, code) {
                self.collect(round.mark, &places)?;
            }
            let mut mark = used().code;
            mark.set(round.mark);
            self.code.insert(round.at, mark);
        }
        self.takes |= round.took;
        self.free.push(round.mark);
        Ok(())
    }

    /// Where strings can be that the loop made and that someone may still want. Nothing if that is not clear.
    fn wanted(&self, round: &Round, condition: Option<&Source>, code: &[&[Instruction]]) -> Option<Vec<Place>> {
        let mut inside = BTreeMap::new();
        if let Some(condition) = condition {
            value_uses(condition, &mut inside);
        }
        code.iter().for_each(|code| uses(code, &mut inside));
        let mut places = Vec::new();
        for (local, uses) in inside {
            let (changed, all) = (uses.lets + uses.sets > 0, self.uses[&local].all);
            // One that nothing outside names ends with the round.
            if !changed || self.function.local_types[local] != Ty::Text || uses.all == all {
                continue;
            }
            match self.homes.get(&local) {
                Some(home) if uses.lets == 0 && round.homes.contains(&local) => places.push(Place::Local(*home)),
                _ => return None,
            }
        }
        places.extend(self.elsewhere());
        Some(places)
    }

    /// The strings of the state and of the reply.
    fn elsewhere(&self) -> Vec<Place> {
        let state = if self.text_state { self.text_cells() } else { Vec::new() };
        let reply = self.reply.iter().zip(&self.module.reply.words).filter(|(_, ty)| **ty == Ty::Text);
        (state.into_iter().map(Place::State))
            .chain(reply.map(|(local, _)| Place::Local(*local)))
            .collect()
    }

    /// Before a function that calls itself last.
    pub(super) fn begin_rounds(&mut self) -> Step<()> {
        let Some(own) = self.callee.plain().filter(|_| self.module.limits.is_some()) else {
            return Ok(());
        };
        if ends_in_own_call(&self.function.body, own) {
            let mark = self.local(Type::I64)?;
            self.store(mark, &used());
            self.round = Some(mark);
        }
        Ok(())
    }

    /// The same for the arguments of the next round.
    pub(super) fn collect_arguments(&mut self) -> Step<()> {
        let Some(mark) = self.round.filter(|_| self.takes) else {
            return Ok(());
        };
        let arguments = (0..self.function.parameters).filter(|at| self.function.local_types[*at] == Ty::Text);
        let places: Vec<Place> = arguments.map(Place::Local).chain(self.elsewhere()).collect();
        self.collect(mark, &places)
    }

    fn held(&self, place: Place) -> Value {
        match place {
            Place::Local(local) => self.read(local),
            Place::State(word) => self.kept_word(word),
        }
    }

    fn hold(&mut self, place: Place, value: Value) {
        match place {
            Place::Local(local) => self.store(local, &value),
            Place::State(word) => self.set_word(word, value),
        }
    }

    /// Gives back what was taken since the mark, except for these strings. Copying them each time could cost more than all
    /// else, so it waits until a sixteenth of the memory is taken.
    fn collect(&mut self, mark: usize, places: &[Place]) -> Step<()> {
        let much = self.module.limits.expect("memory").turn / 16;
        let taken = wide(SUB64, used(), self.read(mark));
        let condition = Value::apply(&[taken, number(much as i64)], Type::I32, |code| code.op(GT64));
        let collect = |writer: &mut Self| {
            let mut kept = Vec::new();
            if places.is_empty() {
                writer.release(Some(writer.read(mark)));
                return Ok(());
            }
            let begin = writer.keep(&used(), &mut kept)?;
            for place in places {
                let copy = writer.routine(Routine::Moved, &[writer.held(*place), writer.read(mark)])?;
                writer.hold(*place, copy);
            }
            let size = writer.keep(&wide(SUB64, used(), begin.clone()), &mut kept)?;
            writer.emit(&Value::apply(
                &[writer.read(mark), begin.clone(), size.clone()],
                Type::I64,
                |code| code.op(COPY),
            ));
            let by = writer.keep(&wide(SUB64, begin.clone(), writer.read(mark)), &mut kept)?;
            for place in places {
                let text = writer.routine(Routine::Slid, &[writer.held(*place), begin.clone(), by.clone()])?;
                writer.hold(*place, text);
            }
            writer.release(Some(wide(ADD64, writer.read(mark), size)));
            writer.free.append(&mut kept);
            Ok(())
        };
        self.when(condition, collect, |_| Ok(()))
    }
}

fn ends_in_own_call(code: &[Instruction], own: usize) -> bool {
    code.iter().any(|instruction| match instruction {
        Instruction::Return(Some(value)) => own_call(value, own).is_some(),
        Instruction::If(_, yes, no) | Instruction::Try(yes, _, no) => ends_in_own_call(yes, own) || ends_in_own_call(no, own),
        Instruction::For(_, _, _, body, _) | Instruction::Loop(body, _) => ends_in_own_call(body, own),
        Instruction::Protect(body, _, _, cleanup, _) => ends_in_own_call(body, own) || ends_in_own_call(cleanup, own),
        _ => false,
    })
}
