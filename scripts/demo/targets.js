// The editor works in image pixels. Follow the text bounds if a font or translation changes.
(() => {
  const rect = selector => document.querySelector(selector).getBoundingClientRect();
  const pixels = (...values) => values.map(value => Math.round(value * devicePixelRatio));
  const code = rect("#booking");
  const time = rect("#time");
  const sea = rect("img");
  const y = time.top + time.height / 2;
  return {
    mosaic: pixels(code.left - 5, code.top, code.width + 10, code.height),
    highlight: pixels(time.left, y + 2, time.right, y - 1),
    pick: pixels(sea.left + sea.width * 0.33, sea.height * 0.63),
  };
})()
