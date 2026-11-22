import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles.css";

// surface any runtime error in the window instead of a white screen
const show = (msg: string) => {
  const el = document.getElementById("root");
  if (el) {
    el.innerHTML = `<pre style="color:#f87171;padding:16px;font:12px monospace;white-space:pre-wrap">${msg.replace(
      /</g,
      "&lt;",
    )}</pre>`;
  }
};
window.addEventListener("error", (e) => show(`${e.message}\n${e.error?.stack ?? ""}`));
window.addEventListener("unhandledrejection", (e) =>
  show(`unhandled rejection: ${String(e.reason)}`),
);

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
