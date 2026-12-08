import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";

// The "!" tells TypeScript: "I'm sure the #root element exists"
createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>
);