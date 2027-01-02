//! Strings: where they are written, found again and given back.
//!
//! New strings go behind all others in the memory of the turn, and nothing is given back at once. Instead every loop ends its
//! round with a look at how much it took since it began. If that is much, it moves the strings that are still wanted down to
//! where the first round began. They can only be in locals that the loop changes, in the state and in the reply, because all
//! else either was there before the loop or ends with the round. An array that was there can hold such strings, and its
//! elements can have moved to new memory.
//!
//! The words of strings in the state are changed when a turn first looks at them, so that in between they mean the same as
//! any other, and back at its end.
use super::*;

/// What a loop needs to give memory back.
pub(super) struct Round {
    /// Holds how much was in use before the loop. The eight bytes before say how much is so much that it gives some back.
    mark: usize,
    /// Where the code of the loop begins.
    at: usize,
    /// Whether anything took memory before.
    took: bool,
    /// Locals of the source that had a value before.
    homes: BTreeSet<usize>,
}

/// Something that holds the word of a string, or an array.
#[derive(Clone, Copy)]
enum Place {
    Local(usize),
    State(usize),
    /// An array of numbers in the state.
    StateArray(usize),
    /// With the words of an element, and which of them are strings.
    Array(usize, usize, i64),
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
        matches!(
            self.callee,
            Callee::Hook(_) | Callee::Start(_) | Callee::Begin(_) | Callee::Receive(_)
        )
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
    pub(super) fn routine(&mut self, routine: Routine, operands: &[Value]) -> Step<Value> {
        self.module.text()?;
        self.module.arrays |= matches!(routine, Routine::NewArray | Routine::Split | Routine::Codepoints | Routine::Opened);
        let function = self.module.function(Callee::Text(routine))?;
        Ok(self.called(function, operands))
    }

    pub(super) fn text_routine(&mut self, routine: Routine, operands: &[&Source], kept: &mut Vec<usize>) -> Step<Value> {
        let wanted = if routine == Routine::FromBool { Type::I32 } else { Type::I64 };
        let sources: Vec<_> = operands.iter().map(|operand| (*operand, Some(wanted))).collect();
        let values = self.operands(&sources, kept)?;
        self.routine(routine, &values)
    }

    /// The strings of the message have to be in its tail. Everything else relies on that. Its arrays get their headers.
    pub(super) fn check_texts(&mut self) -> Step<()> {
        let (inputs, mut wrong) = (self.inputs, None);
        for word in (0..inputs.words.len()).filter(|word| in_tail(inputs.words[*word])) {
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
        self.when(&wrong, fail, |_| Ok(()))?;
        for word in 0..inputs.words.len() {
            let ty = inputs.words[word];
            // The function of a general actor sees the words as locals.
            let unused = !matches!(self.callee, Callee::Receive(_)) && !self.uses.contains_key(&word);
            if !matches!(ty, Ty::Array(_)) || unused {
                continue;
            }
            let (mut code, held) = (Code::default(), elements(self.module.widths, ty));
            code.op(TAIL);
            let mask = |wanted| (held.iter().enumerate()).fold(0, |mask, (at, held)| mask | i64::from(*held == wanted) << at);
            let operands = [
                self.word(word),
                Value::of(code, Type::I64),
                number(held.len() as i64),
                number(mask(Ty::Text)),
                number(mask(Ty::Bool)),
            ];
            let array = self.routine(Routine::Opened, &operands)?;
            let local = self.local(Type::I64)?;
            self.store(local, &array);
            self.mixed.insert(word, local);
        }
        Ok(())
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
            self.change_state();
        }
    }

    fn change_state(&mut self) {
        self.text_state = true;
        self.set_word(self.module.text_mark(), number(2));
    }

    /// An array of the state, for someone who may change it or not.
    pub(super) fn state_array(&mut self, array: usize, changes: bool) -> Value {
        self.text_state = true;
        if changes {
            self.change_state();
        }
        self.kept_word(self.module.array_cell(array))
    }

    /// The array of the state stays where it is, because it may have a name already.
    pub(super) fn assign_state_array(&mut self, array: usize, value: Value, kept: &mut Vec<usize>) -> Step<()> {
        let to = self.state_array(array, true);
        let given = self.routine(Routine::Given, &[to, value])?;
        self.keep(&given, kept)?;
        Ok(())
    }

    fn text_cells(&self) -> Vec<usize> {
        let cells = self.module.state.iter().enumerate();
        cells.filter(|(_, cell)| cell.text || cell.array).map(|(at, _)| at).collect()
    }

    pub(super) fn when(
        &mut self,
        condition: &Value,
        yes: impl FnOnce(&mut Self) -> Step<()>,
        no: impl FnOnce(&mut Self) -> Step<()>,
    ) -> Step<()> {
        self.emit(condition);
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
        let replies = matches!(self.callee, Callee::Receive(_)) && reply.has_tail();
        for value in &mut results {
            if (replies || self.text_state) && !value.stable {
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
        if self.module.arrays {
            // So that no array is at 0.
            let nothing = self.local(Type::I64)?;
            let mut first = Value::apply(&[number(8)], Type::I64, |code| code.op(TAKE)).code;
            first.set(nothing);
            self.code.insert(0, first);
            self.free.push(nothing);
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
            let mut moved = wide(ADD64, self.kept_word(cell), self.read(base));
            if self.module.state[cell].array {
                let (none, whole) = (number(0), number(1));
                moved = self.routine(Routine::Opened, &[moved, none.clone(), whole, none.clone(), none])?;
            }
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
        self.when(&never, give, |_| Ok(()))
    }

    fn end_state(&mut self) -> Step<()> {
        let (base, cells) = (self.base.expect("a local for it"), self.text_cells());
        let (mark, changed) = (self.module.text_mark(), self.mark_is(2));
        let store = |writer: &mut Self| {
            let held = |cell: &usize| {
                let (word, array) = (writer.kept_word(*cell), writer.module.state[*cell].array);
                let word = if array { writer.routine(Routine::Whole, &[word])? } else { word };
                Ok((word, None))
            };
            let texts = cells.iter().map(held).collect::<Step<Vec<_>>>()?;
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
                let (word, base) = (writer.kept_word(*cell), writer.read(base));
                let moved = if writer.module.state[*cell].array {
                    // Nobody changed it.
                    wide(SUB64, arrays::loaded(word), base)
                } else {
                    // An empty one may have moved to the very beginning.
                    writer.routine(Routine::Slid, &[word, base.clone(), base])?
                };
                writer.set_word(*cell, moved);
            }
            Ok(())
        };
        self.when(&changed, store, restore)
    }

    // What leaves the turn.

    /// The same strings next to each other, as words that count from the first, and where they are and how long they are. An array
    /// with strings comes with the words of its elements and which of them are strings.
    fn together(&mut self, texts: Vec<(Value, Option<[i64; 2]>)>, all: &mut Vec<usize>) -> Step<(Vec<Value>, [Value; 2])> {
        if let [(text, None)] = texts.as_slice() {
            // It is a block already.
            let text = self.repeatable(text.clone(), all)?;
            let size = wide(AND64, text.clone(), number(!LOW));
            return Ok((vec![size], [beginning(text.clone()), length(text)]));
        }
        let begin = self.keep(&used(), all)?;
        let mut words = Vec::new();
        for (text, strings) in texts {
            let copy = match strings {
                Some(strings) => self.routine(Routine::Packed, &[text, begin.clone(), number(strings[0]), number(strings[1])])?,
                None => self.routine(Routine::Moved, &[text])?,
            };
            words.push(self.keep(&copy, all)?);
        }
        let size = self.keep(&wide(SUB64, used(), begin.clone()), all)?;
        for text in &mut words {
            *text = self.routine(Routine::Slid, &[text.clone(), begin.clone(), begin.clone()])?;
        }
        Ok((words, [begin, size]))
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
            .filter(|word| in_tail(mail.words[*word]))
            .map(|word| word + before)
            .collect();
        // All of them are found in the order of the source.
        for value in &mut values[..=*places.last().expect("a string")] {
            if !value.stable {
                *value = self.keep(value, kept)?;
            }
        }
        let mut texts = Vec::new();
        for place in &places {
            let (value, ty) = (values[*place].clone(), mail.words[place - before]);
            texts.push(match (ty, self.strings(ty)) {
                (Ty::Text, _) => (value, None),
                (_, 0) => (self.routine(Routine::Whole, &[value])?, None),
                (_, mask) => (value, Some([elements(self.module.widths, ty).len() as i64, mask])),
            });
        }
        let copies = !matches!(texts.as_slice(), [(_, None)]);
        let (texts, [begin, length]) = self.together(texts, kept)?;
        for (place, text) in places.iter().zip(texts) {
            values[*place] = text;
        }
        let own = copies.then(|| begin.clone());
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
        if let Some(places) = self.wanted(&round, condition, code).filter(|_| self.takes) {
            self.collect(round.mark, &places)?;
            self.begin(&round);
        }
        self.takes |= round.took;
        self.free.push(round.mark);
        Ok(())
    }

    /// How much memory may be in use before a loop gives some back. Copying all the time could cost more than all else, so it
    /// waits until another sixteenth of the memory is taken.
    fn much(&self) -> Value {
        let much = self.module.limits.expect("memory").turn / 16;
        wide(ADD64, used(), number(much as i64))
    }

    fn begin(&mut self, round: &Round) {
        let mut code = Value::apply(&[number(8)], Type::I64, |code| code.op(TAKE)).code;
        code.append(&self.much().code);
        code.op(STORE64);
        code.op(USED);
        code.set(round.mark);
        self.height = self.height.max(3);
        self.code.insert(round.at, code);
    }

    /// Where strings can be that the loop made and that someone may still want. Nothing if that is not clear.
    fn wanted(&self, round: &Round, condition: Option<&Source>, code: &[&[Instruction]]) -> Option<Vec<Place>> {
        let mut inside = BTreeMap::new();
        if let Some(condition) = condition {
            value_uses(condition, &mut inside);
        }
        code.iter().for_each(|code| uses(code, &mut inside));
        let mut places = Vec::new();
        let array = |local: &usize| matches!(self.function.local_types[*local], Ty::Array(_));
        let replaced = inside.iter().any(|(local, uses)| uses.sets > 0 && array(local));
        if replaced {
            // What it was before the loop may have another name, and a caller may have it. The checker refuses that today.
            if (0..self.function.parameters).any(|local| array(&local) && self.uses.get(&local).is_some_and(|uses| uses.sets > 0)) {
                return None;
            }
            let others = round.homes.iter().filter(|local| array(local));
            others.for_each(|local| _ = inside.entry(*local).or_default());
        }
        let read = self.only_read(code);
        for (local, uses) in inside {
            // A loop that only reads an array leaves it as it is.
            if !replaced && read.get(&local) == Some(&uses.all) {
                continue;
            }
            let (changed, all) = (uses.lets + uses.sets > 0, self.uses.get(&local).map_or(0, |uses| uses.all));
            let array = array(&local);
            // One that nothing outside names ends with the round. An array changes without a new value for its local.
            if !changed && !array || self.function.local_types[local] != Ty::Text && !array || changed && uses.all == all {
                continue;
            }
            // The arrays in it would have to move as well.
            if self.is_nested(self.function.local_types[local]) {
                return None;
            }
            match self.homes.get(&local) {
                Some(home) if array && uses.lets == 0 && round.homes.contains(&local) => {
                    places.push(self.array_place(self.function.local_types[local], *home))
                }
                _ if array => return None,
                Some(home) if uses.lets == 0 && round.homes.contains(&local) => places.push(Place::Local(*home)),
                _ => return None,
            }
        }
        places.extend(self.elsewhere());
        Some(places)
    }

    /// How often each array is named where nothing can happen to it or to what it holds.
    pub(super) fn only_read(&self, code: &[&[Instruction]]) -> BTreeMap<usize, usize> {
        let mut read = BTreeMap::new();
        let mut note = |value: &Source| {
            if let Source::Local(local) = value
                && matches!(self.function.local_types[*local], Ty::Array(_))
                && !self.is_nested(self.function.local_types[*local])
            {
                *read.entry(*local).or_default() += 1;
            }
        };
        let mut look = |value: &Source| match (Part::of(value), value) {
            (Some(Part::Array(access, _, operand)), _) => {
                let array = match operand {
                    Source::ArrayGet(array, _) => array,
                    operand => operand,
                };
                let numbers =
                    |array: &Source| matches!(array, Source::Local(local) if self.strings(self.function.local_types[*local]) == 0);
                match access {
                    Access::At | Access::Inside | Access::Maybe | Access::Count => note(array),
                    Access::Slot if numbers(array) => note(array),
                    _ => {}
                }
            }
            (_, Source::Call(function, arguments) | Source::CallOrdered(function, arguments, _)) => {
                let slot = |at: usize| match value {
                    Source::CallOrdered(_, _, slots) => slots[at],
                    _ => at,
                };
                let known = [Callee::Plain(*function), Callee::Caught(*function)];
                let Some(callee) = known.iter().find_map(|callee| self.module.known.get(callee)) else {
                    return;
                };
                let changes = &self.module.functions[*callee].changes;
                let same = arguments.iter().enumerate().filter(|(at, _)| !changes[slot(*at)]);
                same.for_each(|(_, argument)| note(argument));
            }
            _ => {}
        };
        code.iter().for_each(|code| values(code, &mut look));
        read
    }

    /// Which parameters are arrays that the function may change, or that something has another name for.
    pub(super) fn changes(&self) -> Vec<bool> {
        let read = self.only_read(&[&self.function.body]);
        let array = |local: usize| matches!(self.function.local_types[local], Ty::Array(_));
        let named = |local| self.uses.get(&local).map_or(0, |uses| uses.all);
        (0..self.function.parameters)
            .map(|local| array(local) && read.get(&local).copied().unwrap_or(0) != named(local))
            .collect()
    }

    /// Which words of an element of such an array are strings.
    fn strings(&self, array: Ty) -> i64 {
        let words = elements(self.module.widths, array).iter().enumerate();
        words.filter(|(_, word)| **word == Ty::Text).fold(0, |mask, (at, _)| mask | 1 << at)
    }

    /// Whether such an array holds arrays. Someone who only looks into it can still change one of those.
    fn is_nested(&self, array: Ty) -> bool {
        elements(self.module.widths, array).iter().any(|word| matches!(word, Ty::Array(_)))
    }

    fn array_place(&self, ty: Ty, home: usize) -> Place {
        Place::Array(home, elements(self.module.widths, ty).len().max(1), self.strings(ty))
    }

    /// The strings and arrays of the state and of the reply.
    fn elsewhere(&self) -> Vec<Place> {
        let state = if self.text_state { self.text_cells() } else { Vec::new() };
        let state = state.into_iter().map(|cell| match self.module.state[cell].array {
            true => Place::StateArray(cell),
            false => Place::State(cell),
        });
        let reply = self.reply.iter().zip(&self.module.reply.words).filter(|(_, ty)| in_tail(**ty));
        let reply = reply.map(|(local, ty)| match ty {
            Ty::Text => Place::Local(*local),
            ty => self.array_place(*ty, *local),
        });
        state.chain(reply).collect()
    }

    /// Before a function that calls itself last.
    pub(super) fn begin_rounds(&mut self) -> Step<()> {
        let Some(own) = self.callee.plain().filter(|_| self.module.limits.is_some()) else {
            return Ok(());
        };
        if ends_in_own_call(&self.function.body, own) {
            let round = Round {
                mark: self.local(Type::I64)?,
                at: self.code.bytes.len(),
                took: false,
                homes: BTreeSet::new(),
            };
            self.round = Some((round, false));
        }
        Ok(())
    }

    pub(super) fn end_rounds(&mut self) {
        if let Some((round, true)) = self.round.take() {
            self.begin(&round);
        }
    }

    /// The same for the arguments of the next round.
    pub(super) fn collect_arguments(&mut self) -> Step<()> {
        let nested = (0..self.function.parameters).any(|at| self.is_nested(self.function.local_types[at]));
        let Some((round, used)) = self.round.as_mut().filter(|_| self.takes && !nested) else {
            return Ok(());
        };
        *used = true;
        let mark = round.mark;
        let arguments = (0..self.function.parameters).filter_map(|at| match self.function.local_types[at] {
            Ty::Text => Some(Place::Local(at)),
            ty @ Ty::Array(_) => Some(self.array_place(ty, at)),
            _ => None,
        });
        let places: Vec<Place> = arguments.chain(self.elsewhere()).collect();
        self.collect(mark, &places)
    }

    fn held(&self, place: Place) -> Value {
        match place {
            Place::Local(local) | Place::Array(local, ..) => self.read(local),
            Place::State(word) | Place::StateArray(word) => self.kept_word(word),
        }
    }

    fn hold(&mut self, place: Place, value: Value) {
        match place {
            Place::Local(local) | Place::Array(local, ..) => self.store(local, &value),
            Place::State(word) | Place::StateArray(word) => self.set_word(word, value),
        }
    }

    /// Gives back what was taken since the mark, except for these strings and arrays. They are copied to new memory with the
    /// places that they have afterwards, and then all move down together.
    fn collect(&mut self, mark: usize, places: &[Place]) -> Step<()> {
        let limit = wide(SUB64, self.read(mark), number(8));
        let most = Value::apply(std::slice::from_ref(&limit), Type::I64, |code| code.op(LOAD64));
        let condition = Value::apply(&[used(), most], Type::I32, |code| code.op(GT64));
        let collect = |writer: &mut Self| {
            let mut kept = Vec::new();
            if places.is_empty() {
                writer.release(Some(writer.read(mark)));
                return Ok(());
            }
            let by = writer.keep(&wide(SUB64, used(), writer.read(mark)), &mut kept)?;
            for place in places {
                let (mut held, mark) = (writer.held(*place), writer.read(mark));
                let routine = match *place {
                    Place::Array(_, _, 0) | Place::StateArray(_) => Routine::CollectedArray,
                    Place::Array(_, words, texts) => {
                        let operands = [held, mark.clone(), by.clone(), number(words as i64), number(texts)];
                        held = writer.routine(Routine::CollectedElements, &operands)?;
                        Routine::CollectedArray
                    }
                    _ => Routine::Collected,
                };
                let copy = writer.routine(routine, &[held, mark, by.clone()])?;
                writer.hold(*place, copy);
            }
            let begin = wide(ADD64, writer.read(mark), by.clone());
            let size = writer.keep(&wide(SUB64, used(), begin.clone()), &mut kept)?;
            writer.emit(&Value::apply(&[writer.read(mark), begin, size.clone()], Type::I64, |code| {
                code.op(COPY)
            }));
            for place in places
                .iter()
                .filter(|place| matches!(place, Place::Array(..) | Place::StateArray(_)))
            {
                let ready = writer.routine(Routine::Ready, &[writer.held(*place)])?;
                writer.hold(*place, ready);
            }
            writer.release(Some(wide(ADD64, writer.read(mark), size)));
            writer.emit(&Value::apply(&[limit, writer.much()], Type::I64, |code| code.op(STORE64)));
            writer.free.append(&mut kept);
            Ok(())
        };
        self.when(&condition, collect, |_| Ok(()))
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
