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
