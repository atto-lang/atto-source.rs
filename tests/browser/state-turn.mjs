// Trusted synchronous Worker boundary, not a general guest authentication API.
// Abort only after the WebAssembly constructor/export has physically unwound.
export function instantiateStateGuest(state, module, imports) {
  try {
    return new WebAssembly.Instance(module, imports);
  } catch (error) {
    state.abort();
    throw error;
  }
}

export function runStateGuestMain(state, instance) {
  let value;
  try {
    value = instance.exports.main();
  } catch (error) {
    state.abort();
    return {ok: false, error};
  }
  try {
    state.complete();
  } catch (error) {
    // A normal Wasm return is not a successful ownership disposition.
    // Never publish a success or retain live tickets on this rejected path.
    state.abort();
    throw error;
  }
  return {ok: true, value};
}
