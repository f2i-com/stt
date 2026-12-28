// The menu in the bar at the top of both sites, and links that lead to the demo.
import { ANCHOR, HEADING_ID } from "./markup.js";

export function setUpNav() {
  const nav = document.querySelector(".sh-nav");
  const toggle = nav?.querySelector(".sh-toggle");
  if (toggle) {
    const open = () => toggle.getAttribute("aria-expanded") === "true";
    const set = (value, focus = false) => {
      toggle.setAttribute("aria-expanded", String(value));
      if (focus) toggle.focus();
    };
    toggle.addEventListener("click", () => set(!open()));
    nav.addEventListener("keydown", (event) => {
      if (event.key !== "Escape" || !open()) return;
      event.stopPropagation();
      set(false, true);
    });
    nav.querySelector(".sh-menu").addEventListener("click", (event) => event.target.closest("a") && set(false));
    document.addEventListener("pointerdown", (event) => open() && !nav.contains(event.target) && set(false));
    // Tabbing out of the menu closes it, so it can't cover whatever has focus next.
    nav.addEventListener("focusout", (event) => event.relatedTarget && !nav.contains(event.relatedTarget) && set(false));
    toggle.hidden = false;
    document.documentElement.dataset.menu = "";
  }

  // Following a link moves the reading position there too. The browser does the scrolling.
  const heading = () => document.getElementById(HEADING_ID);
  const arrive = () => heading()?.focus({ preventScroll: true });
  document.addEventListener("click", (event) => {
    if (event.target.closest?.(`a[href="#${ANCHOR}"]`)) setTimeout(arrive);
  });
  addEventListener("hashchange", () => location.hash === `#${ANCHOR}` && arrive());
  if (location.hash === `#${ANCHOR}`) {
    // A page opened at this address goes there itself, but the studio above keeps changing height
    // while it starts. Stay with the demo until it settles or the visitor does something.
    const stay = () => {
      document.getElementById(ANCHOR)?.scrollIntoView({ behavior: "instant" });
      if (document.activeElement === document.body) arrive();
    };
    const watch = new ResizeObserver(stay);
    const done = new AbortController();
    const leave = () => {
      watch.disconnect();
      done.abort();
    };
    for (const type of ["wheel", "touchstart", "pointerdown", "keydown"]) addEventListener(type, leave, { passive: true, signal: done.signal });
    setTimeout(leave, 12_000);
    watch.observe(document.body);
    stay();
    // The browser clears the focus when it moves to the address itself, just after loading.
    if (document.readyState === "complete") setTimeout(stay, 50);
    else addEventListener("load", () => setTimeout(stay, 50), { once: true });
  }
}
