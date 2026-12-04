# Closed mobile step pilot v1
Opt in with attoc --mobile-step-v1 input.atto -o output.wasm.
Exactly two public declarations in order: counter_step(int,int):int,
main():int. The production checked compiler supplies typed IR. The pilot
admits only a closed no-import, no-heap, no-globals, no-local, no-call,
no-loop scalar subset with returns and conditional branches. The normal
main/panic_code exports remain and the emitter adds atto_mobile_step_v1
(i64,i64)->i64. Default emission is unchanged. The guest can trap on checked
arithmetic; a trusted host must discard a trapped instance, check panic and
validate arguments/results before committing state. No general public export,
actor, native widget or sandbox guarantee. Actual guest qualification pending.
