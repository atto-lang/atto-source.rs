// Exact maximum differs from a count that exceeded Number.MAX_SAFE_INTEGER.
export function recordLoss(loss) {
  if (loss.count === Number.MAX_SAFE_INTEGER) loss.lowerBound = true;
  else loss.count++;
}
