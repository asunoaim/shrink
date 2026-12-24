/** Arrow keys move and choose inside a group of `role="radio"` buttons, as in native radio buttons. */
export function radioKeys(group: HTMLElement) {
  function onKey(e: KeyboardEvent) {
    const step = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
    if (!step || e.altKey || e.ctrlKey || e.metaKey) return;
    const radios = [...group.querySelectorAll<HTMLElement>('[role="radio"]')];
    const at = radios.indexOf(e.target as HTMLElement);
    if (at < 0) return;
    e.preventDefault();
    e.stopPropagation();
    const next = radios[(at + step + radios.length) % radios.length];
    next.focus();
    next.click();
  }
  group.addEventListener("keydown", onKey);
  return { destroy: () => group.removeEventListener("keydown", onKey) };
}
