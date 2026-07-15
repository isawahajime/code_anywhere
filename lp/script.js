const cta = document.querySelector("[data-os-cta]");

if (cta) {
  const platform = navigator.platform.toLowerCase();
  const ua = navigator.userAgent.toLowerCase();
  const isMac = platform.includes("mac");
  const isWindows = platform.includes("win") || ua.includes("windows");

  if (isMac) {
    cta.textContent = "Mac版を無料で入れる";
    cta.href = "https://github.com/tontiruu/code_anywhere/tree/main/mac";
  } else if (isWindows) {
    cta.textContent = "Windows版の設計を見る";
    cta.href = "https://github.com/tontiruu/code_anywhere/tree/main/windows";
  }
}
