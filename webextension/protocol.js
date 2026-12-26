// Shared by the service worker and the isolated content script.
(() => {
  const moods = new Set(["happiness", "sadness", "fear", "anger", "surprise", "disgust"]);

  globalThis.petdProtocol ??= Object.freeze({
    origin(url) {
      try {
        const parsed = new URL(url);
        const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(parsed.hostname);
        if (parsed.protocol === "https:" || (parsed.protocol === "http:" && loopback)) {
          return parsed.origin;
        }
      } catch {
        return null;
      }
      return null;
    },
    mood(message) {
      if (!message || typeof message !== "object" || Object.keys(message).length !== 2) return null;
      if (message.type === "petd:mood" && moods.has(message.mood)) return message.mood;
      if (message.type === "petd:emotion" && moods.has(message.emotion)) return message.emotion;
      return null;
    },
  });
})();
