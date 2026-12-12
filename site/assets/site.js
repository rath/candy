// Leave both posters in place until the visitor can see the demo. An explicit
// pause survives scrolling, tab switches and changes to motion preferences.
const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

function setupDemo(video) {
  if (!video.canPlayType("video/mp4")) return;
  const caption = video.closest("figure").querySelector("figcaption");
  const button = document.createElement("button");
  button.type = "button";
  button.className = "pause";
  let inView = false;
  let userPaused = false;
  let observer;

  function syncButton() {
    button.dataset.paused = video.paused;
    button.setAttribute("aria-label", video.paused ? video.dataset.play : video.dataset.pause);
  }

  function play() {
    // Autoplay may be blocked. Keep the play button available for a gesture.
    video.play().catch(syncButton);
  }

  function updatePlayback() {
    if (!inView || document.hidden || reducedMotion.matches || userPaused) {
      video.pause();
    } else {
      play();
    }
  }

  button.addEventListener("click", () => {
    userPaused = !video.paused;
    if (userPaused) video.pause();
    else play();
  });
  video.addEventListener("play", syncButton);
  video.addEventListener("pause", syncButton);
  syncButton();
  caption.append(button);

  if ("IntersectionObserver" in window) {
    observer = new IntersectionObserver(
      ([entry]) => {
        inView = entry.intersectionRatio >= 0.25;
        updatePlayback();
      },
      { threshold: 0.25 },
    );
    observer.observe(video);
  }
  document.addEventListener("visibilitychange", updatePlayback);
  reducedMotion.addEventListener("change", updatePlayback);
  // A failed <source> reports its error on the child, without bubbling.
  video.addEventListener("error", () => {
    observer?.disconnect();
    document.removeEventListener("visibilitychange", updatePlayback);
    reducedMotion.removeEventListener("change", updatePlayback);
    button.remove();
    video.parentElement.querySelector(".still").classList.remove("still");
    video.remove();
  }, { capture: true, once: true });
}

document.querySelectorAll("video.demo").forEach(setupDemo);

function setupCopy(build) {
  const code = build.querySelector("code");
  const button = build.querySelector("button");
  const status = build.querySelector('[role="status"]');
  const label = button.textContent;
  let reset;
  button.hidden = false;
  button.addEventListener("click", async () => {
    clearTimeout(reset);
    status.classList.remove("copy-error");
    status.textContent = "";
    button.textContent = label;
    try {
      await navigator.clipboard.writeText(code.textContent);
      button.textContent = button.dataset.copied;
      status.textContent = button.dataset.copied;
      reset = setTimeout(() => {
        button.textContent = label;
        status.textContent = "";
      }, 2200);
    } catch {
      // Clipboard access may be denied even in a secure context.
      const range = document.createRange();
      range.selectNodeContents(code);
      const selection = window.getSelection();
      selection.removeAllRanges();
      selection.addRange(range);
      status.classList.add("copy-error");
      status.textContent = button.dataset.failed;
    }
  });
}

if (navigator.clipboard?.writeText) {
  document.querySelectorAll(".build").forEach(setupCopy);
}
