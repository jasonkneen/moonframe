// Links to an app on moonframe.dev: #app-<id> (the id from APPS in home.js)
// opens that app's plate in the viewer, over the plates. While it shows, the
// address bar keeps its anchor, so the page can be shared open on it, and the
// viewer's Copy link button copies it. Uses home.js's viewer: lb, PLATES,
// lbSet, lbIndex, openPlate and closePlate, and its "plate" event.
{
  const link = document.getElementById("lb-link");
  // Replace rather than push, so stepping through apps doesn't fill history.
  const setHash = hash => {
    if (location.hash === hash || (!hash && !location.hash.startsWith("#app-"))) return;
    history.replaceState(null, "", hash || location.pathname + location.search);
  };
  // The viewer opened an image (detail) or closed (no detail).
  lb.addEventListener("plate", e => {
    const id = e.detail?.id;
    link.hidden = !id; link.textContent = "Copy link";
    setHash(id ? `#app-${id}` : "");
  });
  const showsPlates = () => lb.classList.contains("on") && lbSet === PLATES;
  const follow = () => {
    const i = location.hash.startsWith("#app-") ? PLATES.findIndex(p => p.id === location.hash.slice(5)) : -1;
    // Back or a link to another part of the page closes an app left open.
    if (i < 0) { if (showsPlates()) closePlate(); return; }
    document.getElementById(`app-${PLATES[i].id}`).scrollIntoView({ block:"center" });
    if (!(showsPlates() && lbIndex === i)) openPlate(i, PLATES);
  };
  addEventListener("hashchange", follow);
  link.onclick = async () => {
    try { await navigator.clipboard.writeText(location.href); link.textContent = "Copied"; }
    catch { prompt("Link to this app", location.href); }
  };
  follow();
}
