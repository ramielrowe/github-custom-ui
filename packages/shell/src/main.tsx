// First, because it sets the order of the CSS layers. A plugin's CSS could otherwise set another one.
import "./shell.css";

import plugins, { title } from "virtual:custom-ui-plugins";
import { createClient, createRegistry } from "@github-custom-ui/sdk/shell";
import { type ReactNode, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app.tsx";

function start(): ReactNode {
  try {
    const registry = createRegistry(plugins, title);
    // It replaces this page, so that the back button does not lead to it.
    return (
      <App
        api={createClient()}
        registry={registry}
        leaveFor={(address) => window.location.replace(address)}
      />
    );
  } catch (error) {
    console.error(error);
    return (
      <p role="alert" className="p-6 text-danger">
        The plugins do not fit together. {(error as Error).message}.
      </p>
    );
  }
}

const root = document.getElementById("root");
if (!root) throw new Error("The page has no root element");
createRoot(root).render(<StrictMode>{start()}</StrictMode>);
