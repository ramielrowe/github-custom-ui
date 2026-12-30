declare module "virtual:custom-ui-plugins" {
  import type { Plugin } from "@github-custom-ui/sdk";

  /** The plugins that the operator listed, in that order. */
  const plugins: Plugin[];
  export default plugins;
}
