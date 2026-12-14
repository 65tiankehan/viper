import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./styles.css";

async function start() {
  if ((window as unknown as { __VIPER_OVERLAY__?: boolean }).__VIPER_OVERLAY__) {
    document.documentElement.classList.add("viper-overlay-mode");
  }
  // Outside the launcher's WebView (`bun run web`), a bridge to viper-mods.com stands in for Rust.
  if (import.meta.env.DEV && !window.ipc) await import("./webBridge");
  createRoot(document.getElementById("root")!).render(
    <StrictMode>
      <App />
    </StrictMode>
  );
}
start();
