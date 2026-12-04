import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { isTauriRuntime } from "./api/transport";
import "./styles/index.css";

// The native macOS window draws its traffic lights over the page
// (`titleBarStyle: "Overlay"`): leave room for them.
if (isTauriRuntime() && /mac/i.test(navigator.platform)) {
  document.documentElement.classList.add("is-mac-overlay");
}

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
