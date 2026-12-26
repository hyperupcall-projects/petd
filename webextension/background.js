importScripts("protocol.js");

const HOST = "dev.petd.emotions";
let nextRequest = 0;
let sending = false;

chrome.action.onClicked.addListener(async (tab) => {
  if (tab.id === undefined || !petdProtocol.origin(tab.url)) return;
  try {
    const [{ result: enabled }] = await chrome.scripting.executeScript({
      target: { tabId: tab.id },
      files: ["protocol.js", "content.js"],
    });
    await chrome.action.setBadgeText({ tabId: tab.id, text: enabled ? "ON" : "" });
  } catch {
    // The tab may have closed or navigated during injection.
  }
});

chrome.tabs.onUpdated.addListener((tabId, change) => {
  if (change.status === "loading") {
    chrome.action.setBadgeText({ tabId, text: "" }).catch(() => {});
  }
});

chrome.runtime.onMessage.addListener((message, sender) => {
  const origin = petdProtocol.origin(sender.url);
  if (
    sender.id !== chrome.runtime.id || sender.frameId !== 0 ||
    !sender.tab?.active || !origin || sender.origin !== origin
  ) return;

  const emotion = petdProtocol.emotion(message);
  const now = Date.now();
  if (!emotion || sending || now < nextRequest) return;

  sending = true;
  nextRequest = now + 2000;
  chrome.runtime.sendNativeMessage(HOST, { emotion })
    .catch(() => {})
    .finally(() => { sending = false; });
});
