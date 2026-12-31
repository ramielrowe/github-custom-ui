import { Dialog as BaseDialog } from "@base-ui/react/dialog";
import { Menu as BaseMenu } from "@base-ui/react/menu";
import type { ReactNode } from "react";
import { replaceable } from "../extend.tsx";
import { Button } from "./button.tsx";

// Marked as pure, so that an app that shows neither of them leaves out the library behind them.

export interface DialogProps {
  open: boolean;
  /** Called when the person closes it. Set `open` to false then. */
  onClose: () => void;
  title: string;
  children: ReactNode;
}

/** A window above the page. It keeps the focus until it closes, and then gives it back. */
export const Dialog = /* @__PURE__ */ replaceable(
  "ui.dialog",
  ({ open, onClose, title, children }) => (
    <BaseDialog.Root open={open} onOpenChange={(open) => !open && onClose()}>
      <BaseDialog.Portal>
        <BaseDialog.Backdrop className="fixed inset-0 z-10 bg-black/50" />
        <BaseDialog.Popup className="-translate-x-1/2 -translate-y-1/2 fixed top-1/2 left-1/2 z-10 max-h-[90dvh] w-lg max-w-[calc(100vw-2rem)] overflow-auto rounded-box border bg-background p-6 shadow-lg">
          <div className="mb-4 flex items-start justify-between gap-4">
            <BaseDialog.Title className="m-0 wrap-anywhere">{title}</BaseDialog.Title>
            <Button onClick={onClose}>Close</Button>
          </div>
          {children}
        </BaseDialog.Popup>
      </BaseDialog.Portal>
    </BaseDialog.Root>
  ),
  { nests: true },
);

export interface MenuItem {
  label: string;
  onSelect: () => void;
  disabled?: boolean;
}

export interface MenuProps {
  /** What the button says. */
  label: ReactNode;
  items: readonly MenuItem[];
  disabled?: boolean;
}

/** A button that opens a list of actions. */
export const Menu = /* @__PURE__ */ replaceable("ui.menu", ({ label, items, disabled = false }) => (
  <BaseMenu.Root>
    <BaseMenu.Trigger disabled={disabled} render={<Button />}>
      {label}
    </BaseMenu.Trigger>
    <BaseMenu.Portal>
      <BaseMenu.Positioner className="z-10" sideOffset={4} align="end">
        <BaseMenu.Popup className="max-h-(--available-height) min-w-40 overflow-y-auto rounded-box border bg-background py-1 shadow-lg outline-none">
          {items.map(({ label, onSelect, disabled = false }) => (
            <BaseMenu.Item
              key={label}
              onClick={onSelect}
              disabled={disabled}
              className="cursor-pointer px-4 py-1.5 outline-none data-disabled:cursor-default data-highlighted:bg-raised data-disabled:opacity-60"
            >
              {label}
            </BaseMenu.Item>
          ))}
        </BaseMenu.Popup>
      </BaseMenu.Positioner>
    </BaseMenu.Portal>
  </BaseMenu.Root>
));
