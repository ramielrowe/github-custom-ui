import plugins from "virtual:custom-ui-plugins";
import { createClient, createRegistry } from "@github-custom-ui/sdk/shell";
import { type ReactNode, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./app.tsx";
import "./shell.css";

function start(): ReactNode {
  try {
    return <App api={createClient()} registry={createRegistry(plugins)} />;
  } catch (error) {
    console.error(error);
    return <p role="alert">The plugins do not fit together. {(error as Error).message}.</p>;
  }
}

const root = document.getElementById("root");
if (!root) throw new Error("The page has no root element");
createRoot(root).render(<StrictMode>{start()}</StrictMode>);
