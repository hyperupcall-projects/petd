# petd Emotions

The Linux Chrome and Chromium extension lets an approved web page request a
short expression from the running pet.

## Install

1. From the repository root, run `cargo install --locked --path .`. This
   installs both `petd` and `petd-browser-host`.
2. Open `chrome://extensions`, turn on Developer mode, and choose **Load
   unpacked**. Select this `webextension` directory and copy its extension ID.
3. Run `petd browser-host chromium EXTENSION_ID` for Chromium or
   `petd browser-host chrome EXTENSION_ID` for Google Chrome. This registers
   the locally installed host for that extension ID in your browser's
   per-user configuration.
4. Start `petd` in your Wayland session. On a page you trust, click the
   extension's toolbar button. The **ON** badge indicates that the document
   can send requests. Click again or reload the page to revoke access. A new
   document requires a new click.

## Website API

From a top-level HTTPS page, send an emotion to the same window. HTTP is
supported on loopback addresses for local development.

```js
window.postMessage(
  { type: "petd:emotion", emotion: "happiness" },
  window.location.origin,
);
```

The six values are `happiness`, `sadness`, `fear`, `anger`, `surprise`, and
`disgust`. Requests have no website-visible response. The browser sends only
the emotion name through Native Messaging. The host accepts one small, typed
message and forwards that emotion over the daemon's local socket.

The pet can express a browser request for up to three seconds. It can ignore
requests while hidden or busy, while a manual expression is showing, when a
clip is unavailable, or during the cooldown. Reduced motion uses the first
frame as a still pose. You can also choose an expression from the pet's
right-click menu.

## Pet artwork

The default mappings use waving for happiness, the failed pose for sadness,
waiting for fear, and jumping for surprise. Anger and disgust are available
when a pet supplies a mapping. Any mapping to an absent or blank animation
is ignored.

For a pet imported from a local folder, optionally put a `petdEmotions`
object in its `pet.json`. Its keys are the emotion names and its values are
the names of existing animations in that pet's sheet. When supplied, this
object defines that pet's full set of supported emotions.

```json
{
  "id": "my-pet",
  "displayName": "My Pet",
  "spritesheetPath": "spritesheet.webp",
  "petdEmotions": {
    "happiness": "waving",
    "anger": "failed"
  }
}
```
