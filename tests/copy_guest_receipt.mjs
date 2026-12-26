// Host-only receipt validation; never substitutes for executing the compiler.
// Accept Rust's optional single space before coordinates; require explicit artifact absence.
export function validRejection(input, expected, run, artifact) {
  if (run.error || run.signal !== null || run.status !== 1 || artifact || run.stdout !== '') return false;
  if (typeof run.stderr !== 'string' || !/^E_[A-Z0-9_]+$/.test(expected)) return false;
  // Accept one optional LF/CRLF terminator, not arbitrary trailing diagnostics.
  const line = run.stderr.replace(/\r?\n$/, '');
  const prefix = input + ':';
  if (/[\r\n]/.test(line) || !line.startsWith(prefix)) return false;
  const d = /^ ?(\d+):(\d+): (E_[A-Z0-9_]+): .+$/.exec(line.slice(prefix.length));
  return d !== null && d[3] === expected;
}
