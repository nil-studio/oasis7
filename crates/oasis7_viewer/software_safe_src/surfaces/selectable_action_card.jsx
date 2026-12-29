import { Show } from "solid-js";

/**
 * L3 pure declarative selectable entity card primitive.
 *
 * Enforces WCAG / HTML button content-model compliance:
 * - Root `<button type="button">` exposes `aria-pressed` and `data-selected`.
 * - Auxiliary quick-command affordance renders as a non-focusable `<span>`
 *   (never nested `<button>`, `<a href>`, `[role="button"]`, `[role="link"]`,
 *   or `[tabindex]`), paired with keyboard `Enter` activation when selected.
 */
export function SelectableActionCard(props) {
  const isSelected = () => Boolean(props.selected);
  return (
    <button
      type="button"
      class={props.class || "list-item"}
      data-testid={props.testId}
      data-select-kind={props.selectKind}
      data-select-id={props.selectId}
      data-agent-session-status={props.agentSessionStatus}
      data-selected={isSelected()}
      aria-pressed={isSelected() ? "true" : "false"}
      aria-label={props.ariaLabel}
      onClick={() => props.onSelect?.()}
      onDblClick={() => {
        props.onSelect?.();
        props.onOpenSelected?.();
      }}
      onKeyDown={(event) => {
        if (event.key === "Enter" && isSelected() && typeof props.onOpenSelected === "function") {
          event.preventDefault();
          props.onOpenSelected();
        }
      }}
    >
      <div class="list-item__header">
        <div class="list-item__title">{props.title}</div>
        <div class="target-card__header-pills">
          <Show when={props.coords}>
            <span class="target-card__coords-pill" data-testid="target-card-coords">
              {props.coords}
            </span>
          </Show>
          <Show when={isSelected()}>
            <Show when={props.selectedLabel}>
              <span class="list-item__selected-label">{props.selectedLabel}</span>
            </Show>
            <Show when={props.quickActionLabel && typeof props.onOpenSelected === "function"}>
              <span
                class="list-item__quick-command"
                data-testid={props.quickActionTestId || "target-card-open-command"}
                onClick={(event) => {
                  event.stopPropagation();
                  props.onOpenSelected?.();
                }}
              >
                {props.quickActionLabel}
              </span>
            </Show>
          </Show>
        </div>
      </div>
      {props.children}
    </button>
  );
}
