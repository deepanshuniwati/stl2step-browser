// GitHub Pages cannot send frame-ancestors headers. Refuse to render inside
// a frame so the download/conversion UI cannot be clickjacked.
if (window.top !== window.self) {
  document.documentElement.replaceChildren();
  throw new Error("This page must not be framed.");
}
