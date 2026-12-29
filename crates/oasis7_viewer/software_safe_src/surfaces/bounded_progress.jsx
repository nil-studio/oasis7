export function normalizeBoundedProgress(rawValue, rawMax = 100) {
  const numericMax = Number(rawMax);
  const max = Number.isFinite(numericMax) && numericMax > 0 ? numericMax : 100;
  const numericValue = Number(rawValue);
  const value = Number.isFinite(numericValue)
    ? Math.min(max, Math.max(0, numericValue))
    : 0;
  const percent = Math.min(100, Math.max(0, Math.round((value / max) * 100)));
  return { value, max, percent };
}

/**
 * L3 pure declarative bounded progress bar primitive.
 *
 * Enforces dimensional parity between `value` and `max` (`[0, max]`), clamps
 * non-finite or out-of-range inputs deterministically, and avoids mixing
 * mismatched percentage `aria-valuenow` overrides onto basis-point `<progress>` elements.
 */
export function BoundedProgress(props) {
  const metrics = () => normalizeBoundedProgress(props.value, props.max);
  const label = () => String(props.ariaLabel || "").trim() || undefined;
  return (
    <progress
      class={props.class}
      max={metrics().max}
      value={metrics().value}
      aria-label={label()}
      data-testid={props.testId}
      data-progress-pct={String(metrics().percent)}
    />
  );
}
