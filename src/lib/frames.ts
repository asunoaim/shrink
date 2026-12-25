// Pictures for the clip list. One hidden video takes them one at a time, and lets go of the file afterwards.

type Shot = { src: string; time: number; canvas: HTMLCanvasElement; done: () => void };

let video: HTMLVideoElement | undefined;
let queue: Shot[] = [];
let busy = false;
let rest: ReturnType<typeof setTimeout> | undefined;

function draw(v: HTMLVideoElement, canvas: HTMLCanvasElement) {
  const { videoWidth: w, videoHeight: h } = v;
  const scale = Math.max(canvas.width / w, canvas.height / h);
  const [dw, dh] = [w * scale, h * scale];
  canvas.getContext("2d")?.drawImage(v, (canvas.width - dw) / 2, (canvas.height - dh) / 2, dw, dh);
}

function next() {
  const shot = queue.shift();
  if (!shot) {
    busy = false;
    rest = setTimeout(() => {
      video?.removeAttribute("src");
      video?.load();
    }, 5000);
    return;
  }
  busy = true;
  clearTimeout(rest);
  const v = (video ??= Object.assign(document.createElement("video"), { muted: true, preload: "auto" }));
  const finish = (ok: boolean) => {
    clearTimeout(limit);
    v.onseeked = v.onloadeddata = v.onerror = null;
    if (ok && v.videoWidth) {
      draw(v, shot.canvas);
      shot.done();
    }
    next();
  };
  // a file the player can't read keeps the picture from the timeline strip
  const limit = setTimeout(() => finish(false), 5000);
  const seek = () => {
    // "seeked" can come before the frame itself; drawing then gives a black picture
    let frame = 0;
    const shown = () => {
      clearTimeout(late);
      v.cancelVideoFrameCallback(frame);
      finish(true);
    };
    let late: ReturnType<typeof setTimeout> | undefined;
    v.onseeked = () => (late = setTimeout(shown, 400));
    frame = v.requestVideoFrameCallback(shown);
    v.currentTime = shot.time;
  };
  v.onerror = () => finish(false);
  if (v.getAttribute("src") === shot.src && v.readyState >= 2) seek();
  else {
    v.onloadeddata = seek;
    v.src = shot.src;
  }
}

/** Put the picture at `time` on `canvas`. A newer request for the same canvas replaces the older one. */
export function takePicture(src: string, time: number, canvas: HTMLCanvasElement, done: () => void) {
  dropPicture(canvas);
  queue.push({ src, time, canvas, done });
  if (!busy) next();
}

export function dropPicture(canvas: HTMLCanvasElement) {
  queue = queue.filter((s) => s.canvas !== canvas);
}
