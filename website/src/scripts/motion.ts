// Motion as the page moves. See "Motion as the page moves" in site.css for which effect is which.
//
// Things about place follow the scroll: each CSS animation is paused, and this sets how far along
// it is from where its element sits on screen. It glides there rather than jumping, so a mouse
// wheel's steps play as smoothly as a trackpad, and scrolling back plays it back.
// Things that happen play once by themselves, when fully on screen: this marks them `data-in`.
// The page's head adds `.motion` when motion is wanted; without it everything shows finished.

type Edge = [kind: "entry" | "cover", percent: number];
type Scrub = {
  /** Where on screen it is measured. */
  at: Element;
  range: [Edge, Edge];
  anims: Animation[];
  shown: number;
  /** A wave that rings out once its line has played to the end. */
  ring?: HTMLElement;
};

const SCRUBBED = new Set(["open-out", "pull-in", "fill"]);
/** How quickly a scrubbed animation catches up with the page, in ms: about 0.3 s to settle. */
const GLIDE = 90;

if (document.documentElement.classList.contains("motion")) {
  const scrubs: Scrub[] = [];
  const add = (at: Element | null, range: [Edge, Edge], from: Element = at!, ring?: HTMLElement) => {
    if (!at) return;
    const anims = from
      .getAnimations({ subtree: true })
      .filter((a) => a instanceof CSSAnimation && SCRUBBED.has(a.animationName));
    scrubs.push({ at, range, anims, shown: progress(at, range), ring });
  };
  // The panel opens out to its edges as it comes up.
  document.querySelectorAll(".band--deep").forEach((el) => add(el, [["entry", 0], ["entry", 70]]));
  // Made For You slides in from the right.
  document.querySelectorAll(".split--bleed .bleed").forEach((el) => add(el, [["entry", 0], ["cover", 50]]));
  // The wave lines play along as they come up to the middle of the screen.
  document.querySelectorAll<HTMLElement>(".divider").forEach((el) => {
    if (!el.closest(".footer")) add(el, [["entry", 100], ["cover", 46]], el, el);
  });
  // The last one is too near the bottom to reach the middle, so it plays as the footer comes up.
  const foot = document.querySelector(".footer");
  const footLine = foot?.querySelector<HTMLElement>(".divider") ?? undefined;
  if (foot && footLine) add(foot, [["entry", 0], ["entry", 85]], footLine, footLine);

  let raf = 0;
  let last = 0;
  const tick = (now: number) => {
    const k = 1 - Math.exp(-(last ? Math.min(now - last, 64) : 16) / GLIDE);
    last = now;
    let moving = false;
    for (const s of scrubs) {
      const want = progress(s.at, s.range);
      s.shown += (want - s.shown) * k;
      if (Math.abs(want - s.shown) < 0.001) s.shown = want;
      else moving = true;
      draw(s);
    }
    raf = moving ? requestAnimationFrame(tick) : 0;
    if (!moving) last = 0;
  };
  const kick = () => {
    if (!raf) raf = requestAnimationFrame(tick);
  };
  scrubs.forEach(draw);
  addEventListener("scroll", kick, { passive: true });
  addEventListener("resize", kick);

  // Played once, from the start, when the whole of it is on screen (or it fills the screen).
  document.querySelectorAll<HTMLElement>(".meter, .platforms-title, .desk--out").forEach((el) => {
    const go = () => {
      el.setAttribute("data-in", "");
      if (el.matches(".meter")) typeOut(el);
    };
    if (el.getBoundingClientRect().bottom < 0) return go();
    const io = new IntersectionObserver(
      ([e]) => {
        if (e.intersectionRatio > 0.98 || (e.isIntersecting && e.boundingClientRect.height >= innerHeight)) {
          go();
          io.disconnect();
        }
      },
      { threshold: [0, 0.5, 0.99] },
    );
    io.observe(el);
  });
}

/** Types each command a key at a time, at a person's uneven pace, and presses enter. */
function typeOut(meter: HTMLElement) {
  const steps = [...meter.querySelectorAll<HTMLElement>(".step")];
  const run = (i: number) => {
    const step = steps[i];
    if (!step) return meter.setAttribute("data-done", "");
    step.setAttribute("data-on", "");
    const typed = step.querySelector<HTMLElement>(".typed");
    const text = typed?.textContent ?? "";
    let n = 0;
    const key = () => {
      n += 1;
      step.setAttribute("data-keys", "");
      typed!.style.setProperty("--n", String(n));
      if (n < text.length) setTimeout(key, 35 + Math.random() * 50 + (text[n - 1] === " " ? 70 : 0));
      else
        setTimeout(() => {
          step.setAttribute("data-done", "");
          if (step.dataset.run) meter.dispatchEvent(new CustomEvent("run", { detail: step.dataset.run }));
          setTimeout(() => run(i + 1), 500);
        }, 450);
    };
    if (typed && text) setTimeout(key, i ? 350 : 400);
    else run(i + 1);
  };
  run(0);
}

function draw(s: Scrub) {
  for (const a of s.anims) a.currentTime = s.shown * 1000;
  if (!s.ring) return;
  // The wave rides the tip of the played line, which is scaled from its left edge.
  const played = s.ring.querySelector<HTMLElement>(".hum-wave__played");
  const wave = s.ring.querySelector<SVGElement>("svg");
  if (played && wave) wave.style.transform = `translateX(${-(1 - s.shown) * played.offsetWidth}px)`;
  if (s.shown > 0.985) s.ring.setAttribute("data-rung", "");
  else if (s.shown < 0.97) s.ring.removeAttribute("data-rung");
}

/** How far into its range an element is, 0 to 1, as CSS view timelines count it. */
function progress(el: Element, [from, to]: [Edge, Edge]) {
  const r = el.getBoundingClientRect();
  const vh = innerHeight;
  // Where the element's top is at each edge of the range.
  const top = ([kind, p]: Edge) => vh - (p / 100) * (kind === "entry" ? Math.min(r.height, vh) : vh + r.height);
  const a = top(from);
  const b = top(to);
  return Math.min(1, Math.max(0, (a - r.top) / (a - b)));
}
