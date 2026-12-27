// The panel draws itself in moments. Once in some 80 starts right after a killed browser, on a computer with two threads, it stayed empty; why is not known.
// It is then loaded again, with more patience each time, and says so when that does not help. A recording is not touched by that: it runs elsewhere.
{
  const tries = Number(sessionStorage.getItem('tries') ?? 0);
  setTimeout(() => {
    if (document.getElementById('app').childElementCount) return sessionStorage.removeItem('tries');
    if (tries < 3) { sessionStorage.setItem('tries', tries + 1); return location.reload(); }
    sessionStorage.removeItem('tries');
    document.getElementById('app').textContent = 'OPR did not start. Close this panel and open it again.';
  }, 10000 * 2 ** tries);
}
