(() => {
  // This script runs in the extension's isolated world, only after a toolbar
  // click. Running it again revokes the grant for this document.
  if (globalThis.stopPetdMoodBridge) {
    globalThis.stopPetdMoodBridge();
    return false;
  }
  const origin = petdProtocol.origin(location.href);
  if (window !== window.top || !origin) return false;

  let nextRequest = 0;
  const receiveMood = (event) => {
    if (event.source !== window || event.origin !== origin) return;
    const mood = petdProtocol.mood(event.data);
    const now = performance.now();
    if (!mood || now < nextRequest) return;
    nextRequest = now + 2000;
    chrome.runtime.sendMessage({ type: "petd:mood", mood }).catch(() => {});
  };

  const stop = () => {
    window.removeEventListener("message", receiveMood);
    window.removeEventListener("pagehide", stop);
    delete globalThis.stopPetdMoodBridge;
  };
  globalThis.stopPetdMoodBridge = stop;
  window.addEventListener("message", receiveMood);
  window.addEventListener("pagehide", stop);
  return true;
})();
