(() => {
  // This script runs in the extension's isolated world, only after a toolbar
  // click. Running it again revokes the grant for this document.
  if (globalThis.stopPetdEmotionBridge) {
    globalThis.stopPetdEmotionBridge();
    return false;
  }
  const origin = petdProtocol.origin(location.href);
  if (window !== window.top || !origin) return false;

  let nextRequest = 0;
  const receiveEmotion = (event) => {
    if (event.source !== window || event.origin !== origin) return;
    const emotion = petdProtocol.emotion(event.data);
    const now = performance.now();
    if (!emotion || now < nextRequest) return;
    nextRequest = now + 2000;
    chrome.runtime.sendMessage({ type: "petd:emotion", emotion }).catch(() => {});
  };

  const stop = () => {
    window.removeEventListener("message", receiveEmotion);
    window.removeEventListener("pagehide", stop);
    delete globalThis.stopPetdEmotionBridge;
  };
  globalThis.stopPetdEmotionBridge = stop;
  window.addEventListener("message", receiveEmotion);
  window.addEventListener("pagehide", stop);
  return true;
})();
