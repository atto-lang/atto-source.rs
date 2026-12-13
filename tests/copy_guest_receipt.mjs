// Host-only receipt validation; never substitutes for executing the compiler.
// Accept Rust's optional single space before coordinates; require explicit artifact absence.
export function validRejection(input, expected, run, artifact) {
  if (typeof input !== "string" || !input || /[\r\n\0]/.test(input)) return false;
  if (typeof expected !== "string" || !/^E_[A-Z0-9_]+$/.test(expected)) return false;
  if (!run || (run.error !== undefined && run.error !== null) ||
      run.signal !== null || run.status !== 1 || artifact !== false || run.stdout !== "" ||
      typeof run.stderr !== "string") return false;
  const line = run.stderr.replace(/\r?\n$/, "");
  const prefix = input + ":";
  if (/[\r\n\0]/.test(line) || !line.startsWith(prefix)) return false;
  const location = line.slice(prefix.length);
  const m = /^ ?([1-9][0-9]*):([1-9][0-9]*): (E_[A-Z0-9_]+): \S.*$/u.exec(location);
  return m !== null && m[0] === location &&
    Number.isSafeInteger(Number(m[1])) && Number.isSafeInteger(Number(m[2])) &&
    m[3] === expected;
}
