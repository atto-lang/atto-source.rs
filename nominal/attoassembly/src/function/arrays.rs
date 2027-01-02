//! Arrays: how the program reaches their elements. See `routines.rs` for how they lie in memory.
use super::*;

fn number(value: i64) -> Value {
    Value::constant(Type::I64, value)
}

pub(super) fn loaded(address: Value) -> Value {
    Value::apply(&[address], Type::I64, |code| code.op(LOAD64))
}

fn count(array: Value, width: usize) -> Value {
    let bytes = Value::apply(&[loaded(array), number(32)], Type::I64, |code| code.op(SHR64_UNSIGNED));
    Value::apply(&[bytes, number(8 * width as i64)], Type::I64, |code| code.op(DIV64))
}

/// The address of an element that is there.
fn inside(array: Value, index: Value, width: usize) -> Value {
    let first = Value::apply(&[loaded(array), number(LOW)], Type::I64, |code| code.op(AND64));
    let behind = Value::apply(&[index, number(8 * width as i64)], Type::I64, |code| code.op(MUL64));
    Value::apply(&[first, behind], Type::I64, |code| code.op(ADD64))
}

impl Writer<'_, '_> {
    /// `width` is how many words an element has, for `Load` which of them, and for `New` how many bytes there are.
    pub(super) fn access(&mut self, access: Access, width: usize, operand: &Source, kept: &mut Vec<usize>) -> Step<Value> {
        self.module.text()?;
        let bytes = number(8 * width as i64);
        let operands = match operand {
            _ if access == Access::New => vec![],
            Source::ArrayGet(array, index) if access != Access::Load => {
                self.operands(&[(array, Some(Type::I64)), (index, Some(Type::I64))], kept)?
            }
            operand => vec![self.operand(operand, Some(Type::I64), kept)?],
        };
        Ok(match (access, operands.as_slice()) {
            (Access::New, _) => self.routine(Routine::NewArray, &[number(width as i64)])?,
            (Access::Load, [address]) if width == 0 => loaded(address.clone()),
            (Access::Load, [address]) => loaded(Value::apply(&[address.clone(), bytes], Type::I64, |code| code.op(ADD64))),
            (Access::Count, [array]) => count(array.clone(), width),
            (Access::Grow, [array]) => self.routine(Routine::Grow, &[array.clone(), bytes])?,
            (Access::Pop, [array]) => self.routine(Routine::Pop, &[array.clone(), bytes])?,
            (Access::Inside, [array, index]) => inside(array.clone(), index.clone(), width),
            (Access::Maybe, [array, index]) => self.routine(Routine::Maybe, &[array.clone(), index.clone(), bytes])?,
            (Access::At | Access::Slot, [array, index]) if self.catches() => {
                // A fault of the machine could not be caught.
                let array = self.repeatable(array.clone(), kept)?;
                let index = self.repeatable(index.clone(), kept)?;
                let test = |op, limit| Value::apply(&[index.clone(), limit], Type::I32, |code| code.op(op));
                let wrong = [test(LT64, number(0)), test(GE64, count(array.clone(), width))];
                self.throw_if(&Value::apply(&wrong, Type::I32, |code| code.op(OR)))?;
                inside(array, index, width)
            }
            (Access::At | Access::Slot, [array, index]) => self.routine(Routine::At, &[array.clone(), index.clone(), bytes])?,
            _ => return Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_ARRAY".into())),
        })
    }

    /// Stores a word of an element.
    pub(super) fn put(&mut self, address: &Source, word: &Source, value: &Source, kept: &mut Vec<usize>) -> Step<Value> {
        let Source::Int(word) = word else {
            return Err(Stop::Refused("E_NOMINAL_ATTOASSEMBLY_ARRAY".into()));
        };
        let mut both = self.operands(&[(address, Some(Type::I64)), (value, Some(Type::I64))], kept)?;
        if *word > 0 {
            both[0] = Value::apply(&[both[0].clone(), number(8 * word)], Type::I64, |code| code.op(ADD64));
        }
        self.emit(&Value::apply(&both, Type::I64, |code| code.op(STORE64)));
        Ok(Value::constant(Type::I32, 0))
    }
}
