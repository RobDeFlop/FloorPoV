// The test page has access to one temporary recording through the Tauri asset protocol.
window.addEventListener("DOMContentLoaded", async () => {
  const video = document.createElement("video");
  video.muted = true;
  video.addEventListener("error", () => { document.title = `qa:error-${video.error.code}`; });
  document.body.append(video);
  try {
    document.title = "qa-step:play";
    video.src = window.__TAURI_INTERNALS__.convertFileSrc(fixture.path);
    await video.play();
    video.pause();
    if (!Number.isFinite(video.duration) || video.videoWidth !== 640 || video.videoHeight !== 360) {
      throw new Error("geometry");
    }
    for (const time of [...fixture.markers, ...fixture.markers.toReversed()]) {
      if (time >= video.duration) throw new Error("duration");
      document.title = `qa-step:seek ${time.toFixed(3)} from ${video.currentTime.toFixed(3)}`;
      const seeked = new Promise((resolve) => video.addEventListener("seeked", resolve, { once: true }));
      video.currentTime = time;
      await seeked;
      if (Math.abs(video.currentTime - time) > 0.05 || video.readyState < video.HAVE_CURRENT_DATA) {
        throw new Error("seek");
      }
    }
    document.title = "qa:passed";
  } catch (error) {
    document.title = `qa:failed-${error.name}: ${error.message}`;
  }
});
