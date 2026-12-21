import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { applyCachedAppearance } from "./appearance";
import "./styles.css";

// Apply the cached theme and interface size before the first frame.
applyCachedAppearance();

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
